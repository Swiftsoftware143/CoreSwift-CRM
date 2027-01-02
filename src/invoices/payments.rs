//! ONE payment connector for invoices, whichever processor the workspace connected (NMI or
//! Electronic Payments): charge on its hosted page, refund, and apply the signed payment update.
//!
//! THE CARD RULE, ONCE. No card number ever reaches this app: the buyer types the card on the
//! processor's hosted page, and the pay-start arm here refuses a body that carries anything
//! card-shaped. A charge becomes real money only when the processor's SIGNED webhook arrives
//! (`payment_processors::webhooks` → `payment_processors::fulfil::after_verified` →
//! `apply_verified_payment`) — the browser coming back from the hosted page is a claim, not proof.
//!
//! ONE CHARGE PER PRESS. `invoice_payments` holds at most one `pending` row per invoice (a partial
//! unique index); a second press of Pay inside the reuse window answers the SAME hosted page and
//! makes no second charge request. A repeated processor update matches the row only while it is
//! still `pending`, so the second delivery records nothing.

use crate::errors::AppError;
use crate::invoices::service::{self, InvoiceRow, PaymentRow};
use crate::payment_processors::adapters::{self, ChargeRequest};
use crate::payment_processors::slots::{self, Slot};
use crate::AppState;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

/// The two processors an invoice may use. Stripe and PayPal are NOT offered for invoices (David's
/// rule; their code stays in `payment_processors` untouched until he confirms nothing uses it).
pub const INVOICE_PROVIDERS: [&str; 2] = ["nmi", "epi"];
/// What a "Record a payment" may be. A card payment comes through the Pay page, never here.
pub const MANUAL_KINDS: [&str; 3] = ["cash", "cheque", "other"];

pub struct InvoiceProcessor {
    pub provider: String,
    pub slot: Slot,
}

/// The workspace's OWN connected NMI or EPI slot (each account connects its own processor account;
/// no platform fallback for an invoice).
pub async fn resolve_processor(db: &PgPool, tenant: Uuid) -> Result<InvoiceProcessor, AppError> {
    let active = slots::active_for(db, tenant)
        .await
        .map(|(p, _)| p)
        .filter(|p| INVOICE_PROVIDERS.contains(&p.as_str()));
    let mut order: Vec<&str> = Vec::new();
    if let Some(a) = active.as_deref() {
        order.push(a);
    }
    for p in INVOICE_PROVIDERS {
        if !order.contains(&p) {
            order.push(p);
        }
    }
    for provider in order {
        if let Some(slot) = slots::load(db, tenant, provider)
            .await
            .map_err(AppError::Database)?
            .filter(Slot::configured)
        {
            return Ok(InvoiceProcessor {
                provider: provider.to_string(),
                slot,
            });
        }
    }
    Err(AppError::ServiceUnavailable(
        "Invoices can be paid through NMI or Electronic Payments, and neither is connected on this \
         workspace yet. Connect one under Integration Center → Payment processors, then choose it. \
         Nothing was charged."
            .to_string(),
    ))
}

pub struct PaymentStart {
    pub payment_id: Uuid,
    pub redirect_url: String,
    pub amount_cents: i64,
    pub reused: bool,
    pub provider: String,
}

/// Start (or reuse) the hosted charge for an invoice. Returns the processor's hosted page URL — the
/// browser is sent there and the card never touches this app.
pub async fn start_charge(
    state: &AppState,
    tenant: Uuid,
    inv: &InvoiceRow,
    amount_cents: i64,
) -> Result<PaymentStart, AppError> {
    let balance = service::balance_cents(inv);
    match inv.status.as_str() {
        "draft" => {
            return Err(AppError::Conflict(
                "This invoice has not been sent yet, so there is nothing to pay.".to_string(),
            ))
        }
        "void" => {
            return Err(AppError::Conflict(
                "This invoice was voided, so there is nothing to pay.".to_string(),
            ))
        }
        "paid" | "refunded" => {
            return Err(AppError::Conflict(
                "This invoice is already paid — thank you.".to_string(),
            ))
        }
        _ => {}
    }
    if balance <= 0 {
        return Err(AppError::Conflict(
            "This invoice has no balance left to pay.".to_string(),
        ));
    }
    if amount_cents <= 0 || amount_cents > balance {
        return Err(AppError::Validation(format!(
            "The amount must be between 1 cent and the {} still owed.",
            service::money(balance, &inv.currency)
        )));
    }
    let processor = resolve_processor(&state.db, tenant).await?;

    // Serialize on the invoice row: two presses of Pay at once cannot both create a charge.
    let mut tx = state.db.begin().await.map_err(AppError::Database)?;
    sqlx::query("SELECT id FROM invoices WHERE id = $1 AND tenant_id = $2 FOR UPDATE")
        .bind(inv.id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(AppError::Database)?;

    let pending: Option<PaymentRow> = sqlx::query_as(
        "SELECT * FROM invoice_payments
          WHERE invoice_id = $1 AND tenant_id = $2 AND status = 'pending'
          ORDER BY created_at DESC LIMIT 1 FOR UPDATE",
    )
    .bind(inv.id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::Database)?;

    if let Some(p) = pending {
        let fresh =
            p.created_at > Utc::now() - chrono::Duration::minutes(service::PENDING_REUSE_MINUTES);
        if p.amount_cents == amount_cents
            && p.provider.as_deref() == Some(processor.provider.as_str())
            && p.hosted_url.is_some()
            && fresh
        {
            tx.commit().await.map_err(AppError::Database)?;
            return Ok(PaymentStart {
                payment_id: p.id,
                redirect_url: p.hosted_url.unwrap_or_default(),
                amount_cents: p.amount_cents,
                reused: true,
                provider: processor.provider,
            });
        }
        sqlx::query(
            "UPDATE invoice_payments SET status = 'expired', updated_at = NOW() WHERE id = $1",
        )
        .bind(p.id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::Database)?;
    }

    let payment: PaymentRow = sqlx::query_as(
        "INSERT INTO invoice_payments
            (tenant_id, invoice_id, amount_cents, currency, kind, provider, status)
         VALUES ($1,$2,$3,$4,'processor',$5,'pending') RETURNING *",
    )
    .bind(tenant)
    .bind(inv.id)
    .bind(amount_cents)
    .bind(&inv.currency)
    .bind(&processor.provider)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    tx.commit().await.map_err(AppError::Database)?;

    let success_url = format!(
        "{}/api/payment-webhooks/invoice-return?s={}&aid={}",
        service::PUBLIC_BASE_URL,
        payment.id,
        tenant
    );
    let cancel_url = format!(
        "{}/i/{}?cancelled=1",
        service::PUBLIC_BASE_URL,
        inv.public_code
    );
    let req = ChargeRequest {
        amount_cents,
        currency: inv.currency.clone(),
        description: format!("Invoice {}", inv.invoice_number),
        reference: payment.id,
        reference_kind: "invoice",
        affiliate_id: None,
        // Keep the card with the processor when this link carries a one-click upsell — that handle
        // is the only thing a later upsell charge uses (kanban t_2cfbb71f, Card 6C).
        store_card: crate::invoices::offers::link_wants_vault(&state.db, inv).await
            || crate::subscriptions::service::invoice_wants_card(&state.db, tenant, inv.id).await,
        success_url,
        cancel_url,
    };
    match adapters::create_charge(&processor.slot, &req).await {
        Ok(charge) => {
            sqlx::query(
                "UPDATE invoice_payments
                    SET provider_session_id = $2, hosted_url = $3, updated_at = NOW()
                  WHERE id = $1",
            )
            .bind(payment.id)
            .bind(&charge.session_id)
            .bind(&charge.url)
            .execute(&state.db)
            .await
            .map_err(AppError::Database)?;
            tracing::info!(
                tenant = %tenant,
                invoice = %inv.invoice_number,
                payment = %payment.id,
                provider = %processor.provider,
                amount_cents,
                "invoice payment hosted page opened"
            );
            Ok(PaymentStart {
                payment_id: payment.id,
                redirect_url: charge.url,
                amount_cents,
                reused: false,
                provider: processor.provider,
            })
        }
        Err(e) => {
            let _ = sqlx::query(
                "UPDATE invoice_payments SET status = 'failed', updated_at = NOW() WHERE id = $1",
            )
            .bind(payment.id)
            .execute(&state.db)
            .await;
            Err(e)
        }
    }
}

/// The buyer's browser came back through NMI's redirect: complete the tokenized sale. Never changes
/// an invoice — the signed webhook is the confirmation (same rule as the plan checkout).
pub async fn complete_nmi_return(
    state: &AppState,
    payment_id: Uuid,
    token_id: &str,
) -> Result<String, AppError> {
    let payment: Option<PaymentRow> = sqlx::query_as(
        "SELECT * FROM invoice_payments WHERE id = $1 AND provider = 'nmi' AND kind = 'processor'",
    )
    .bind(payment_id)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    let Some(payment) = payment else {
        return Err(AppError::NotFound("That payment was not found.".into()));
    };
    if payment.status != "pending" {
        return Err(AppError::Conflict(
            "This payment was already handled — nothing more to do.".into(),
        ));
    }
    let slot = slots::load(&state.db, payment.tenant_id, "nmi")
        .await
        .map_err(AppError::Database)?
        .filter(Slot::configured)
        .ok_or_else(|| {
            AppError::ServiceUnavailable(
                "NMI is not connected on this account, so the card could not be completed."
                    .to_string(),
            )
        })?;
    let order_id = payment.id.to_string();
    let sale = adapters::complete_nmi(&slot, token_id, payment.amount_cents, &order_id).await?;
    // The processor's handle for the card it just kept (NMI Customer Vault). Written on the payment
    // row — never a card number — so a one-click upsell can charge it after the payment lands.
    if let Some(vault_id) = sale.vault_id.as_deref() {
        let _ = sqlx::query(
            "UPDATE invoice_payments SET vault_id = $2, updated_at = NOW()
              WHERE id = $1 AND vault_id IS NULL",
        )
        .bind(payment.id)
        .bind(vault_id)
        .execute(&state.db)
        .await;
    }
    // The card details the processor answered (last four, expiry, brand) — never a card number.
    if sale.card_last4.is_some() || sale.card_exp_month.is_some() || sale.card_brand.is_some() {
        let _ = sqlx::query(
            "UPDATE invoice_payments
                SET card_last4 = COALESCE($2, card_last4), card_brand = COALESCE($3, card_brand),
                    card_exp_month = COALESCE($4, card_exp_month), card_exp_year = COALESCE($5, card_exp_year),
                    updated_at = NOW()
              WHERE id = $1",
        )
        .bind(payment.id)
        .bind(&sale.card_last4)
        .bind(&sale.card_brand)
        .bind(sale.card_exp_month)
        .bind(sale.card_exp_year)
        .execute(&state.db)
        .await;
    }
    Ok(sale.txn_id)
}

/// How the invoice return hop should describe a failed card completion (kanban t_5d47fad0).
/// A processor that ANSWERED and declined is a refusal — safe to say nothing more will be charged
/// from this page. A call that never got an answer (transport error, the processor's own 5xx, any
/// unexpected error) is ambiguous: a hold may exist, so the screen must not claim a flat
/// "not charged".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReturnFailure {
    Refused,
    Unanswered,
}

pub fn classify_return_failure(e: &AppError) -> ReturnFailure {
    match e {
        AppError::FailedDependency(m)
            if m.contains("could not be reached") || m.contains("HTTP 5") =>
        {
            ReturnFailure::Unanswered
        }
        AppError::FailedDependency(_) => ReturnFailure::Refused,
        AppError::ServiceUnavailable(_) => ReturnFailure::Refused,
        AppError::NotFound(_) | AppError::Conflict(_) => ReturnFailure::Refused,
        _ => ReturnFailure::Unanswered,
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ManualPaymentInput {
    pub amount_cents: Option<i64>,
    /// cash | cheque | other
    pub kind: Option<String>,
    pub note: Option<String>,
    pub paid_at: Option<DateTime<Utc>>,
}

/// "Record a payment" — cash, cheque or other. Same money step as a card payment: the invoice moves
/// to Partly paid or Paid, the revenue row is written once, and the triggers fire.
pub async fn record_manual_payment(
    state: &AppState,
    tenant: Uuid,
    actor: Option<Uuid>,
    actor_name: Option<&str>,
    invoice_id: Uuid,
    input: ManualPaymentInput,
) -> Result<(InvoiceRow, PaymentRow), AppError> {
    let inv = service::get_invoice(&state.db, tenant, invoice_id).await?;
    match inv.status.as_str() {
        "draft" => {
            return Err(AppError::Conflict(
                "Send the invoice before recording a payment against it.".to_string(),
            ))
        }
        "void" => {
            return Err(AppError::Conflict(
                "This invoice was voided — a voided invoice cannot take a payment.".to_string(),
            ))
        }
        "paid" | "refunded" => {
            return Err(AppError::Conflict(
                "This invoice is already paid — record a refund instead of another payment."
                    .to_string(),
            ))
        }
        _ => {}
    }
    let kind = input
        .kind
        .as_deref()
        .map(|k| k.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "cash".to_string());
    if !MANUAL_KINDS.contains(&kind.as_str()) {
        return Err(AppError::Validation(
            "Record a payment as cash, cheque or other — a card payment goes through the customer's \
             Pay page."
                .to_string(),
        ));
    }
    let balance = service::balance_cents(&inv);
    let amount = input.amount_cents.unwrap_or(balance);
    if amount <= 0 {
        return Err(AppError::Validation(
            "The payment amount must be more than zero.".into(),
        ));
    }
    if amount > balance {
        return Err(AppError::Validation(format!(
            "That is more than the {} still owed on {}.",
            service::money(balance, &inv.currency),
            inv.invoice_number
        )));
    }
    let note = input
        .note
        .as_deref()
        .map(|s| crate::security::free_text::strip_nul(s.trim()))
        .filter(|s| !s.is_empty());
    let paid_at = input.paid_at.unwrap_or_else(Utc::now);

    let mut tx = state.db.begin().await.map_err(AppError::Database)?;
    let payment: PaymentRow = sqlx::query_as(
        "INSERT INTO invoice_payments
            (tenant_id, invoice_id, amount_cents, currency, kind, status, paid_at, note, recorded_by)
         VALUES ($1,$2,$3,$4,$5,'succeeded',$6,$7,$8) RETURNING *",
    )
    .bind(tenant)
    .bind(inv.id)
    .bind(amount)
    .bind(&inv.currency)
    .bind(&kind)
    .bind(paid_at)
    .bind(&note)
    .bind(actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    let (updated, outcome) = apply_succeeded_in_tx(&mut tx, &payment).await?;
    tx.commit().await.map_err(AppError::Database)?;
    after_payment_committed(state, &updated, &payment, &outcome, actor_name).await;
    let fresh = service::get_invoice(&state.db, tenant, invoice_id).await?;
    Ok((fresh, payment))
}

#[derive(Debug, Clone, Deserialize)]
pub struct RefundInput {
    pub payment_id: Option<Uuid>,
    pub amount_cents: Option<i64>,
    pub reason: Option<String>,
}

/// Refund a payment: a card payment is refunded through the processor first, then the invoice and
/// the revenue row are updated. Cash/cheque refunds are recorded directly. The refund lowers what
/// was kept, so the invoice can drop back to Partly paid (or become Refunded) and the revenue
/// report reads the new amount on its very next load.
pub async fn refund_payment(
    state: &AppState,
    tenant: Uuid,
    _actor: Option<Uuid>,
    actor_name: Option<&str>,
    invoice_id: Uuid,
    input: RefundInput,
) -> Result<InvoiceRow, AppError> {
    let inv = service::get_invoice(&state.db, tenant, invoice_id).await?;
    let payment: PaymentRow = match input.payment_id {
        Some(pid) => sqlx::query_as::<_, PaymentRow>(
            "SELECT * FROM invoice_payments WHERE id = $1 AND invoice_id = $2 AND tenant_id = $3",
        )
        .bind(pid)
        .bind(inv.id)
        .bind(tenant)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::Database)?
        .ok_or_else(|| AppError::NotFound("That payment is not on this invoice.".into()))?,
        None => sqlx::query_as::<_, PaymentRow>(
            "SELECT * FROM invoice_payments
              WHERE invoice_id = $1 AND tenant_id = $2 AND status = 'succeeded'
                AND amount_cents > refunded_cents
              ORDER BY created_at DESC LIMIT 1",
        )
        .bind(inv.id)
        .bind(tenant)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::Database)?
        .ok_or_else(|| AppError::NotFound("This invoice has no payment left to refund.".into()))?,
    };
    if payment.status != "succeeded" {
        return Err(AppError::Conflict(format!(
            "That payment is {} — only a completed payment can be refunded.",
            payment.status
        )));
    }
    let refundable = (payment.amount_cents - payment.refunded_cents).max(0);
    if refundable <= 0 {
        return Err(AppError::Conflict(
            "That payment has already been fully refunded.".into(),
        ));
    }
    let amount = input.amount_cents.unwrap_or(refundable);
    if amount <= 0 || amount > refundable {
        return Err(AppError::Validation(format!(
            "The refund must be between 1 cent and the {} still refundable on that payment.",
            service::money(refundable, &payment.currency)
        )));
    }
    let reason = input
        .reason
        .as_deref()
        .map(|s| crate::security::free_text::strip_nul(s.trim()))
        .filter(|s| !s.is_empty());

    // An accepted bump is money of its OWN and has its own refund path (`offers::refund_offer`):
    // a plain invoice refund may not take the offer's money, or the ledger would count it twice.
    let offers_kept =
        crate::invoices::offers::accepted_offer_cents_kept_db(&state.db, tenant, inv.id).await;
    if offers_kept > 0 && amount > refundable - offers_kept {
        return Err(AppError::Conflict(format!(
            "This invoice includes an added offer of {}. Refund the offer from its own line, and \
             plain-refund no more than {} here.",
            service::money(offers_kept, &payment.currency),
            service::money((refundable - offers_kept).max(0), &payment.currency)
        )));
    }

    // A card refund goes through the processor BEFORE any of our rows change.
    let mut refund_ref: Option<String> = None;
    if payment.kind == "processor" {
        let provider = payment.provider.clone().unwrap_or_default();
        if !INVOICE_PROVIDERS.contains(&provider.as_str()) {
            return Err(AppError::ServiceUnavailable(format!(
                "This payment was taken through {} — only NMI and Electronic Payments refunds are \
                 connected for invoices here. Nothing was refunded.",
                slots::provider_name(&provider)
            )));
        }
        let slot = slots::load(&state.db, tenant, &provider)
            .await
            .map_err(AppError::Database)?
            .filter(Slot::configured)
            .ok_or_else(|| {
                AppError::ServiceUnavailable(format!(
                    "{} is not connected on this workspace, so the card refund could not be sent. \
                     Nothing was refunded.",
                    slots::provider_name(&provider)
                ))
            })?;
        let txn = payment.provider_txn_id.clone().ok_or_else(|| {
            AppError::Conflict(
                "That payment carries no processor transaction id, so it cannot be refunded \
                 through the processor."
                    .to_string(),
            )
        })?;
        let id = adapters::refund(&slot, &txn, amount, &payment.currency).await?;
        refund_ref = Some(id);
    }

    let mut tx = state.db.begin().await.map_err(AppError::Database)?;
    let updated_payment: PaymentRow = sqlx::query_as(
        "UPDATE invoice_payments
            SET refunded_cents = refunded_cents + $2,
                status = CASE WHEN refunded_cents + $2 >= amount_cents THEN 'refunded' ELSE status END,
                updated_at = NOW()
          WHERE id = $1 AND tenant_id = $3 AND status = 'succeeded'
            AND amount_cents - refunded_cents >= $2
          RETURNING *",
    )
    .bind(payment.id)
    .bind(amount)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::Database)?
    .ok_or_else(|| AppError::Conflict("That payment has already changed — nothing was refunded.".into()))?;
    let _ = updated_payment;

    // The invoice: refunded total up; status follows the money actually kept.
    let inv_row: InvoiceRow = sqlx::query_as(
        "UPDATE invoices
            SET refunded_cents = refunded_cents + $3, updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2 RETURNING *",
    )
    .bind(inv.id)
    .bind(tenant)
    .bind(amount)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    let net = service::net_paid_cents(&inv_row);
    let new_status = if net <= 0 {
        "refunded"
    } else if net >= inv_row.total_cents {
        "paid"
    } else {
        "partly_paid"
    };
    let inv_row: InvoiceRow = sqlx::query_as(
        "UPDATE invoices SET status = $3, paid_at = CASE WHEN $3 = 'refunded' THEN NULL ELSE paid_at END,
                              updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2 RETURNING *",
    )
    .bind(inv.id)
    .bind(tenant)
    .bind(new_status)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;

    write_purchase_row(&mut tx, &inv_row, None).await?;

    // A discount code's use comes back ONLY when the purchase is fully refunded (net kept is
    // zero). A partial refund leaves the redemption — and the count — alone.
    if new_status == "refunded" {
        crate::invoices::coupons::restore_on_full_refund(&mut tx, tenant, inv.id).await;
    }

    let _ = sqlx::query(
        "INSERT INTO invoice_events (tenant_id, invoice_id, kind, message, actor_name, detail)
         VALUES ($1,$2,'refund',$3,$4,$5) ON CONFLICT DO NOTHING",
    )
    .bind(tenant)
    .bind(inv.id)
    .bind(format!(
        "Refunded {} ({}){}",
        service::money(amount, &inv_row.currency),
        payment.kind,
        reason
            .as_deref()
            .map(|r| format!(" — {r}"))
            .unwrap_or_default()
    ))
    .bind(actor_name)
    .bind(json!({ "payment_id": payment.id, "amount_cents": amount, "refund_ref": refund_ref }))
    .execute(&mut *tx)
    .await;
    tx.commit().await.map_err(AppError::Database)?;

    service::contact_event(
        &state.db,
        tenant,
        inv_row.contact_id,
        &format!(
            "Invoice {} refunded {} — {}",
            inv_row.invoice_number,
            service::money(amount, &inv_row.currency),
            service::status_label(&inv_row.status)
        ),
        "invoice_refunded",
        json!({ "invoice_id": inv_row.id, "payment_id": payment.id, "amount_cents": amount }),
    )
    .await;
    // The refund lowers the affiliate's earning to the money actually kept (kanban t_7ed58583).
    if let Err(e) = crate::invoices::affiliates::sync_invoice(&state.db, tenant, inv_row.id).await {
        tracing::warn!(error = %e, invoice = %inv_row.id, "affiliate commission sync after refund failed");
    }
    // A FULL refund ends the digital download access (kanban t_134285b1, Card 6F). A partial
    // refund keeps it — the seller can still revoke it from the console.
    if inv_row.status == "refunded" {
        crate::invoices::delivery::on_full_refund(
            &state.db,
            tenant,
            inv_row.id,
            "Refunded in full",
        )
        .await;
    }
    tracing::info!(
        tenant = %tenant,
        invoice = %inv_row.invoice_number,
        payment = %payment.id,
        amount_cents = amount,
        status = %inv_row.status,
        "invoice refund recorded"
    );
    Ok(inv_row)
}

/// What one succeeded payment did to the invoice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaymentOutcome {
    pub newly_paid: bool,
    pub partly: bool,
}

/// Apply one SUCCEEDED payment inside the caller's transaction: the invoice's paid total, the
/// status (Partly paid / Paid), the ONE purchases row that carries the invoice's money into the
/// revenue report, and the payment/paid events. Idempotent by the caller: a payment row can only
/// flip to succeeded once.
pub async fn apply_succeeded_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    payment: &PaymentRow,
) -> Result<(InvoiceRow, PaymentOutcome), AppError> {
    // Lock the invoice row: two payments landing at once add up, never overwrite each other.
    let inv: InvoiceRow =
        sqlx::query_as("SELECT * FROM invoices WHERE id = $1 AND tenant_id = $2 FOR UPDATE")
            .bind(payment.invoice_id)
            .bind(payment.tenant_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(AppError::Database)?;

    let new_paid = inv.paid_cents + payment.amount_cents;
    let net = (new_paid - inv.refunded_cents).max(0);
    let was_paid = inv.status == "paid";
    let newly_paid = net >= inv.total_cents;
    let partly = !newly_paid && net > 0;
    let new_status = if newly_paid {
        "paid"
    } else if partly {
        "partly_paid"
    } else {
        inv.status.as_str()
    };
    let updated: InvoiceRow = sqlx::query_as(
        "UPDATE invoices
            SET paid_cents = $3,
                status = $4,
                paid_at = CASE WHEN $4 = 'paid' THEN COALESCE(paid_at, NOW()) ELSE paid_at END,
                updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2 RETURNING *",
    )
    .bind(inv.id)
    .bind(inv.tenant_id)
    .bind(new_paid)
    .bind(new_status)
    .fetch_one(&mut **tx)
    .await
    .map_err(AppError::Database)?;

    // ONE purchases row per invoice (source='invoice', external_ref=invoice id): the amount is the
    // money kept (paid − refunded) and the status is 'paid' while anything is kept, 'refunded' once
    // everything was given back. The revenue report reads it, so a refund lowers it on next read.
    write_purchase_row(tx, &updated, None).await?;

    // Events: one 'payment' per payment row, one 'partly_paid', one 'paid'.
    let _ = sqlx::query(
        "INSERT INTO invoice_events (tenant_id, invoice_id, kind, message, detail)
         VALUES ($1,$2,'payment',$3,$4) ON CONFLICT DO NOTHING",
    )
    .bind(payment.tenant_id)
    .bind(inv.id)
    .bind(format!(
        "Payment received {} ({})",
        service::money(payment.amount_cents, &payment.currency),
        payment.kind
    ))
    .bind(json!({ "payment_id": payment.id, "amount_cents": payment.amount_cents }))
    .execute(&mut **tx)
    .await;
    if partly {
        let _ = sqlx::query(
            "INSERT INTO invoice_events (tenant_id, invoice_id, kind, message, detail)
             VALUES ($1,$2,'partly_paid',$3,$4) ON CONFLICT DO NOTHING",
        )
        .bind(payment.tenant_id)
        .bind(inv.id)
        .bind(format!(
            "Partly paid — {} of {} received",
            service::money(net, &updated.currency),
            service::money(updated.total_cents, &updated.currency)
        ))
        .bind(json!({ "payment_id": payment.id }))
        .execute(&mut **tx)
        .await;
    }
    if newly_paid && !was_paid {
        let _ = sqlx::query(
            "INSERT INTO invoice_events (tenant_id, invoice_id, kind, message, detail)
             VALUES ($1,$2,'paid',$3,$4) ON CONFLICT DO NOTHING",
        )
        .bind(payment.tenant_id)
        .bind(inv.id)
        .bind(format!(
            "Paid in full — {}",
            service::money(updated.total_cents, &updated.currency)
        ))
        .bind(json!({ "payment_id": payment.id }))
        .execute(&mut **tx)
        .await;
        // A discount code on this invoice is now REDEEMED: the use it reserved becomes the use
        // it spent.
        crate::invoices::coupons::mark_redeemed(tx, payment.tenant_id, inv.id).await;
    }
    Ok((updated, PaymentOutcome { newly_paid, partly }))
}

/// The rows in the purchases ledger for one invoice.
///
///   * the invoice's OWN row (`external_ref` = invoice id) carries the base money. When the invoice
///     was paid IN FULL and carried order bumps, each accepted bump is its OWN row instead
///     (`external_ref` = `<invoice>:bump:<offer>`), tied to the buyer and to this original purchase
///     (`parent_purchase_id`), so the revenue report counts the link's item and every accepted
///     offer exactly once;
///   * an accepted upsell is its own invoice, so its row is that invoice's own row and it also
///     points at the original purchase through `parent_purchase_id`.
///
/// `link_steps` is the step count a payment link sale was checked out through.
pub(crate) async fn write_purchase_row(
    tx: &mut Transaction<'_, Postgres>,
    inv: &InvoiceRow,
    link_steps: Option<i16>,
) -> Result<(), AppError> {
    let first: Option<(Option<Uuid>, String)> = sqlx::query_as(
        "SELECT product_id, name FROM invoice_items
          WHERE invoice_id = $1 AND tenant_id = $2 AND checkout_offer_id IS NULL
          ORDER BY position ASC, id ASC LIMIT 1",
    )
    .bind(inv.id)
    .bind(inv.tenant_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(AppError::Database)?;
    let product_id = first.as_ref().and_then(|(pid, _)| *pid);
    let product_name = first
        .map(|(_, n)| n)
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| format!("Invoice {}", inv.invoice_number));
    let steps: Option<i16> = match link_steps {
        Some(s) => Some(s),
        None => match inv.payment_link_id {
            Some(lid) => sqlx::query_scalar::<_, i16>(
                "SELECT checkout_steps FROM payment_links WHERE id = $1 AND tenant_id = $2",
            )
            .bind(lid)
            .bind(inv.tenant_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(AppError::Database)?,
            None => None,
        },
    };
    let net = service::net_paid_cents(inv);
    // "Paid in full" is about the money RECEIVED (a partial refund of an offer must not un-make the
    // sale): the link's item and its bumps are split once paid_cents covers the invoice total.
    let full = inv.paid_cents >= inv.total_cents;

    // Does this invoice carry bumps? Their lines are the invoice's own, their money their own.
    let bump_lines: Vec<(Option<Uuid>, String, i64)> = sqlx::query_as(
        "SELECT ii.checkout_offer_id, ii.name, ii.line_total_cents FROM invoice_items ii
          WHERE ii.invoice_id = $1 AND ii.tenant_id = $2 AND ii.checkout_offer_id IS NOT NULL
            AND EXISTS (SELECT 1 FROM checkout_offers o
                         WHERE o.id = ii.checkout_offer_id AND o.tenant_id = ii.tenant_id
                           AND o.kind = 'bump')
          ORDER BY ii.position ASC, ii.id ASC",
    )
    .bind(inv.id)
    .bind(inv.tenant_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(AppError::Database)?;
    // paid in full with bumps → the bump decisions exist (one per offer) and take their money out
    // of the invoice's own row; before that the row simply carries what was taken so far.
    let mut bump_rows: Vec<(Uuid, i64, i64)> = Vec::new(); // (offer, list price, kept)
    if full && !bump_lines.is_empty() {
        for (offer_id, name, total) in &bump_lines {
            let Some(oid) = offer_id else { continue };
            sqlx::query(
                "INSERT INTO checkout_offer_decisions
                    (tenant_id, offer_id, offer_kind, original_invoice_id, contact_id, state, title,
                     price_cents)
                 VALUES ($1,$2,'bump',$3,$4,'accepted',$5,$6)
                 ON CONFLICT (tenant_id, offer_id, original_invoice_id) DO NOTHING",
            )
            .bind(inv.tenant_id)
            .bind(oid)
            .bind(inv.id)
            .bind(inv.contact_id)
            .bind(name)
            .bind(total)
            .execute(&mut **tx)
            .await
            .map_err(AppError::Database)?;
        }
        let decisions: Vec<(Uuid, i64, i64)> = sqlx::query_as(
            "SELECT offer_id, price_cents, refunded_cents FROM checkout_offer_decisions
              WHERE tenant_id = $1 AND original_invoice_id = $2 AND offer_kind = 'bump'
                AND state = 'accepted'",
        )
        .bind(inv.tenant_id)
        .bind(inv.id)
        .fetch_all(&mut **tx)
        .await
        .map_err(AppError::Database)?;
        for (offer_id, price, refunded) in decisions {
            bump_rows.push((offer_id, price, (price - refunded).max(0)));
        }
    }
    let offers_net: i64 = bump_rows.iter().map(|(_, _, c)| *c).sum();
    let base_net = (net - offers_net).max(0);
    let status = if base_net > 0 { "paid" } else { "refunded" };

    // An offer's OWN invoice (an upsell) points back at the purchase it was added to.
    let (own_offer_id, parent_invoice_id): (Option<Uuid>, Option<Uuid>) = sqlx::query_as(
        "SELECT checkout_offer_id, parent_invoice_id FROM invoices WHERE id = $1 AND tenant_id = $2",
    )
    .bind(inv.id)
    .bind(inv.tenant_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(AppError::Database)?
    .unwrap_or((None, None));
    let parent_purchase_id: Option<Uuid> = match parent_invoice_id {
        Some(pid) => sqlx::query_scalar(
            "SELECT id FROM purchases WHERE tenant_id = $1 AND source = 'invoice'
                AND external_ref = $2",
        )
        .bind(inv.tenant_id)
        .bind(pid.to_string())
        .fetch_optional(&mut **tx)
        .await
        .map_err(AppError::Database)?,
        None => None,
    };
    let own_kind: Option<&str> = own_offer_id.map(|_| "upsell");

    // The discount as money: amount_cents above is what was actually taken (net of refunds),
    // pre_discount_cents is the list total before the code, discount_cents is the amount off and
    // coupon_code names the code (empty for a typed discount). The revenue report reads
    // amount_cents, so a discounted sale counts the discounted money, never the list price.
    sqlx::query(
        "INSERT INTO purchases
            (tenant_id, contact_id, product_id, product_name, amount_cents, currency, status,
             interval, source, external_ref, paid_at, note, checkout_steps, payment_link_id,
             coupon_id, coupon_code, discount_cents, pre_discount_cents,
             parent_purchase_id, checkout_offer_id, offer_kind, group_id)
         VALUES ($1,$2,$3,$4,$5,$6,$7,'one_off','invoice',$8,
                 CASE WHEN $7 = 'paid' THEN NOW() ELSE NULL END, $9, $10, $11,
                 $12, $13, $14, $15, $16, $17, $18,
                 (SELECT p.group_id FROM products p WHERE p.id = $3 AND p.tenant_id = $1))
         ON CONFLICT (tenant_id, source, external_ref) WHERE external_ref IS NOT NULL
         DO UPDATE SET amount_cents = EXCLUDED.amount_cents, status = EXCLUDED.status,
                       currency = EXCLUDED.currency,
                       paid_at = COALESCE(purchases.paid_at, EXCLUDED.paid_at),
                       checkout_steps = COALESCE(EXCLUDED.checkout_steps, purchases.checkout_steps),
                       payment_link_id = COALESCE(purchases.payment_link_id, EXCLUDED.payment_link_id),
                       coupon_id = EXCLUDED.coupon_id,
                       coupon_code = EXCLUDED.coupon_code,
                       discount_cents = EXCLUDED.discount_cents,
                       pre_discount_cents = EXCLUDED.pre_discount_cents,
                       parent_purchase_id = COALESCE(purchases.parent_purchase_id, EXCLUDED.parent_purchase_id),
                       checkout_offer_id = EXCLUDED.checkout_offer_id,
                       offer_kind = EXCLUDED.offer_kind,
                       group_id = COALESCE(purchases.group_id, EXCLUDED.group_id),
                       updated_at = NOW()",
    )
    .bind(inv.tenant_id)
    .bind(inv.contact_id)
    .bind(product_id)
    .bind(&product_name)
    .bind(base_net)
    .bind(&inv.currency)
    .bind(status)
    .bind(inv.id.to_string())
    .bind(format!("Invoice {}", inv.invoice_number))
    .bind(steps)
    .bind(inv.payment_link_id)
    .bind(inv.coupon_id)
    .bind(&inv.coupon_code)
    .bind(inv.discount_cents)
    .bind(inv.subtotal_cents)
    .bind(parent_purchase_id)
    .bind(own_offer_id)
    .bind(own_kind)
    .execute(&mut **tx)
    .await
    .map_err(AppError::Database)?;

    if bump_rows.is_empty() {
        return Ok(());
    }
    let base_purchase_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM purchases WHERE tenant_id = $1 AND source = 'invoice' AND external_ref = $2",
    )
    .bind(inv.tenant_id)
    .bind(inv.id.to_string())
    .fetch_optional(&mut **tx)
    .await
    .map_err(AppError::Database)?;

    // Each accepted bump: its own purchase row, tied to the same buyer and to the original purchase.
    for (offer_id, price, kept) in &bump_rows {
        let offer: Option<(Option<Uuid>, String)> = sqlx::query_as(
            "SELECT product_id, title FROM checkout_offers WHERE id = $1 AND tenant_id = $2",
        )
        .bind(offer_id)
        .bind(inv.tenant_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(AppError::Database)?;
        let (o_product, o_title) = offer.unwrap_or((None, "Added offer".to_string()));
        let ext = format!("{}:bump:{}", inv.id, offer_id);
        let b_status = if *kept > 0 { "paid" } else { "refunded" };
        sqlx::query(
            "INSERT INTO purchases
                (tenant_id, contact_id, product_id, product_name, amount_cents, currency, status,
                 interval, source, external_ref, paid_at, note, checkout_steps, payment_link_id,
                 discount_cents, pre_discount_cents, parent_purchase_id, checkout_offer_id,
                 offer_kind, group_id)
             VALUES ($1,$2,$3,$4,$5,$6,$7,'one_off','invoice',$8,
                     CASE WHEN $7 = 'paid' THEN NOW() ELSE NULL END, $9, $10, $11,
                     0, $12, $13, $14, 'bump',
                     COALESCE(
                       (SELECT p.group_id FROM products p WHERE p.id = $3 AND p.tenant_id = $1),
                       (SELECT b.group_id FROM purchases b WHERE b.id = $13 AND b.tenant_id = $1)))
             ON CONFLICT (tenant_id, source, external_ref) WHERE external_ref IS NOT NULL
             DO UPDATE SET amount_cents = EXCLUDED.amount_cents, status = EXCLUDED.status,
                           product_name = EXCLUDED.product_name,
                           paid_at = COALESCE(purchases.paid_at, EXCLUDED.paid_at),
                           parent_purchase_id = COALESCE(purchases.parent_purchase_id, EXCLUDED.parent_purchase_id),
                           group_id = COALESCE(purchases.group_id, EXCLUDED.group_id),
                           updated_at = NOW()",
        )
        .bind(inv.tenant_id)
        .bind(inv.contact_id)
        .bind(o_product)
        .bind(&o_title)
        .bind(*kept)
        .bind(&inv.currency)
        .bind(b_status)
        .bind(&ext)
        .bind(format!("Added offer on invoice {}", inv.invoice_number))
        .bind(steps)
        .bind(inv.payment_link_id)
        .bind(*price)
        .bind(base_purchase_id)
        .bind(offer_id)
        .execute(&mut **tx)
        .await
        .map_err(AppError::Database)?;
        let purchase_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM purchases WHERE tenant_id = $1 AND source = 'invoice' AND external_ref = $2",
        )
        .bind(inv.tenant_id)
        .bind(&ext)
        .fetch_optional(&mut **tx)
        .await
        .map_err(AppError::Database)?;
        sqlx::query(
            "UPDATE checkout_offer_decisions SET purchase_id = $4, updated_at = NOW()
              WHERE tenant_id = $1 AND offer_id = $2 AND original_invoice_id = $3",
        )
        .bind(inv.tenant_id)
        .bind(offer_id)
        .bind(inv.id)
        .bind(purchase_id)
        .execute(&mut **tx)
        .await
        .map_err(AppError::Database)?;
    }
    Ok(())
}

/// What an invoice paid FOR (kanban t_aa197a08): its first non-offer line item, plus the catalogue
/// product's own names (name, slug, SKU) when the line names one. That is the same item
/// `write_purchase_row` files the purchase under, and it is what a PurchaseMade rule limited to
/// one product (`trigger_config.service` / `product_slug` / `product_id`) is matched against.
/// `None` only when the invoice carries no line item at all.
pub(crate) async fn purchase_subject_of_invoice(
    db: &PgPool,
    inv: &InvoiceRow,
) -> Option<crate::events::dispatcher::PurchaseSubject> {
    let row: Option<(
        Option<Uuid>,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT ii.product_id, ii.name, p.name, p.slug, p.sku
           FROM invoice_items ii
           LEFT JOIN products p ON p.id = ii.product_id AND p.tenant_id = ii.tenant_id
          WHERE ii.invoice_id = $1 AND ii.tenant_id = $2 AND ii.checkout_offer_id IS NULL
          ORDER BY ii.position ASC, ii.id ASC LIMIT 1",
    )
    .bind(inv.id)
    .bind(inv.tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let (product_id, line_name, pname, slug, sku) = row?;
    let labels: Vec<&str> = [
        Some(line_name.as_str()),
        pname.as_deref(),
        slug.as_deref(),
        sku.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect();
    Some(crate::events::dispatcher::PurchaseSubject::from_parts(
        product_id, &labels,
    ))
}

/// After the money transaction committed: triggers, timeline, stock-ups (a payment link's use
/// count / attribution / product tag), the receipt email.
pub(crate) async fn after_payment_committed(
    state: &AppState,
    inv: &InvoiceRow,
    payment: &PaymentRow,
    outcome: &PaymentOutcome,
    actor_name: Option<&str>,
) {
    let db = &state.db;
    let tenant = inv.tenant_id;
    let was_full = outcome.newly_paid;
    // Is this an accepted offer's OWN invoice (a one-click upsell)? Its money is the offer's, not a
    // second sale, so it fires its own trigger instead of a second InvoicePaid / PurchaseMade.
    let is_offer_invoice: bool = sqlx::query_scalar::<_, Option<Uuid>>(
        "SELECT checkout_offer_id FROM invoices WHERE id = $1 AND tenant_id = $2",
    )
    .bind(inv.id)
    .bind(tenant)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .flatten()
    .is_some();

    if was_full {
        if !is_offer_invoice {
            service::fire_trigger(db, tenant, inv.contact_id, "InvoicePaid").await;
            // CouponRedeemed: the code on this invoice has just been redeemed — a follow-up can fire
            // on the FIRST redemption (the entry ledger keeps it to one per contact per code).
            if let Some(cid) = inv.coupon_id {
                if let Some(c) = crate::invoices::coupons::find_by_id(db, tenant, cid).await {
                    crate::invoices::coupons::fire_coupon_redeemed(db, tenant, inv.contact_id, &c)
                        .await;
                }
            }
            // Purchase means a deal is won or an invoice is paid: stop the sales follow-ups and start
            // the after-sale flows (fires PurchaseMade). WHAT WAS BOUGHT travels with it (kanban
            // t_aa197a08) so a rule limited to one product fires only for its own product.
            let product = purchase_subject_of_invoice(db, inv).await;
            crate::automation::stop_rules::on_purchase(
                db,
                tenant,
                inv.contact_id,
                &format!("invoice {} paid", inv.invoice_number),
                product.as_ref(),
            )
            .await;
            // An overdue reminder waiting on this contact is closed now that the invoice is paid.
            let _ = sqlx::query(
                "UPDATE automation_entries ae
                    SET exited_at = NOW(), exit_reason = 'invoice paid'
                   FROM automation_rules r
                  WHERE ae.rule_id = r.id AND ae.tenant_id = $1 AND ae.contact_id = $2
                    AND ae.exited_at IS NULL
                    AND r.trigger_type IN ('InvoiceOverdue', 'invoice.overdue')",
            )
            .bind(tenant)
            .bind(inv.contact_id)
            .execute(db)
            .await;
        }
    } else if outcome.partly {
        service::fire_trigger(db, tenant, inv.contact_id, "InvoicePartlyPaid").await;
    }
    if was_full {
        // The offer triggers this payment earned: BumpAccepted (a bump paid with the invoice) or
        // UpsellAccepted (the offer's own invoice was paid).
        crate::invoices::offers::on_invoice_paid(db, inv).await;
        // SUBSCRIPTIONS (kanban t_80381fca, Card 15): a paid sale of a recurring item writes the
        // subscription record and schedules its reminders; a payment on the customer's own
        // subscription invoice swaps the card and settles the renewal.
        if let Err(e) = crate::subscriptions::service::on_invoice_paid(db, inv, payment).await {
            tracing::warn!(invoice = %inv.invoice_number, error = %e,
                "subscription record after payment could not be written");
        }
    }

    service::contact_event(
        db,
        tenant,
        inv.contact_id,
        &format!(
            "Invoice {} — {} {} ({})",
            inv.invoice_number,
            service::money(payment.amount_cents, &payment.currency),
            payment.kind,
            service::status_label(&inv.status)
        ),
        "invoice_payment",
        json!({
            "invoice_id": inv.id,
            "payment_id": payment.id,
            "amount_cents": payment.amount_cents,
            "status": inv.status
        }),
    )
    .await;

    // A payment link sale: count the use, record the link's attribution, apply the product tag.
    if let Some(link_id) = inv.payment_link_id {
        let _ = sqlx::query(
            "UPDATE payment_links SET uses_count = uses_count + 1, updated_at = NOW()
              WHERE id = $1 AND tenant_id = $2",
        )
        .bind(link_id)
        .bind(tenant)
        .execute(db)
        .await;
        crate::invoices::links::after_link_sale(db, tenant, link_id, inv.contact_id, inv).await;
    }

    // The affiliate program (kanban t_7ed58583, Card 6E): the commission follows the invoice's
    // money actually collected — written once per invoice (unique index), lowered by refunds.
    if inv.affiliate_id.is_some() || inv.affiliate_code.is_some() {
        let inv_now = service::get_invoice(db, tenant, inv.id).await.ok();
        let id_for_sync = inv_now.as_ref().map(|i| i.id).unwrap_or(inv.id);
        if let Err(e) = crate::invoices::affiliates::sync_invoice(db, tenant, id_for_sync).await {
            tracing::warn!(error = %e, invoice = %inv.id, "affiliate commission sync failed");
        }
    }

    // Digital delivery (kanban t_134285b1, Card 6F): a paid invoice carrying a product with a
    // deliverable gets its ONE per-purchase download access here — after the processor confirmed
    // the payment, never on the browser's return page.
    if was_full {
        crate::invoices::delivery::on_invoice_paid(state, inv).await;
    }

    // The ITEM'S OWN automation (kanban t_c794675f, Card 14): a product's "When bought, start" flow
    // (`products.after_purchase_flow` names an automation rule) enters the buyer once the sale is
    // paid. Best effort: a missing or inactive rule is a no-op, never an unpaid receipt.
    if was_full && !is_offer_invoice {
        if let Err(e) = fire_product_automation(db, inv).await {
            tracing::warn!(error = %e, invoice = %inv.id, "the item's after-purchase automation could not start");
        }
    }

    email_receipt(db, inv, payment, actor_name).await;
}

/// Enter the buyer into the item's own after-purchase automation, when the product names one
/// (`products.after_purchase_flow`, matched by rule NAME inside this workspace). Not found, inactive,
/// or the plan refusing automations = a silent no-op.
async fn fire_product_automation(db: &PgPool, inv: &InvoiceRow) -> Result<(), sqlx::Error> {
    let flow: Option<String> = sqlx::query_scalar(
        "SELECT NULLIF(btrim(coalesce(p.after_purchase_flow, '')), '')
           FROM invoice_items ii
           JOIN products p ON p.id = ii.product_id AND p.tenant_id = ii.tenant_id
          WHERE ii.invoice_id = $1 AND ii.tenant_id = $2 AND ii.product_id IS NOT NULL
          ORDER BY ii.position LIMIT 1",
    )
    .bind(inv.id)
    .bind(inv.tenant_id)
    .fetch_optional(db)
    .await?
    .flatten();
    let Some(name) = flow else {
        return Ok(());
    };
    let rule: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM automation_rules
          WHERE tenant_id = $1 AND is_active IS NOT FALSE
            AND lower(btrim(name)) = lower(btrim($2))
          ORDER BY created_at LIMIT 1",
    )
    .bind(inv.tenant_id)
    .bind(&name)
    .fetch_optional(db)
    .await?;
    if let Some(rule_id) = rule {
        let _ = crate::automation::engine::start_automation(
            db,
            inv.tenant_id,
            rule_id,
            inv.contact_id,
            None,
            "product purchase",
        )
        .await;
    }
    Ok(())
}

/// The signed-webhook arm (`payment_processors::fulfil::after_verified`): a verified payment update
/// from NMI or EPI. The UPDATE is guarded on `status = 'pending'`, so a repeated delivery matches
/// nothing and records nothing twice. Returns true when it applied an invoice payment.
pub async fn apply_verified_payment(
    state: &AppState,
    provider: &str,
    ids: &[String],
    txn: Option<&str>,
) -> Result<bool, AppError> {
    if ids.is_empty() {
        return Ok(false);
    }
    let mut tx = state.db.begin().await.map_err(AppError::Database)?;
    let paid: Option<PaymentRow> = sqlx::query_as(
        "UPDATE invoice_payments
            SET status = 'succeeded',
                provider_txn_id = COALESCE($3, provider_txn_id),
                paid_at = COALESCE(paid_at, NOW()),
                updated_at = NOW()
          WHERE provider = $1 AND kind = 'processor' AND status = 'pending'
            AND (id::text = ANY($2) OR provider_session_id = ANY($2))
          RETURNING *",
    )
    .bind(provider)
    .bind(ids)
    .bind(txn)
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    let Some(payment) = paid else {
        tx.rollback().await.ok();
        return Ok(false);
    };
    let (inv, outcome) = apply_succeeded_in_tx(&mut tx, &payment).await?;
    tx.commit().await.map_err(AppError::Database)?;
    tracing::info!(
        tenant = %inv.tenant_id,
        invoice = %inv.invoice_number,
        payment = %payment.id,
        amount_cents = payment.amount_cents,
        status = %inv.status,
        provider,
        txn = txn.unwrap_or("(none)"),
        "verified payment applied to an invoice"
    );
    after_payment_committed(state, &inv, &payment, &outcome, None).await;
    Ok(true)
}

// ── Email ───────────────────────────────────────────────────────────────────────────────────────

async fn tenant_name(db: &PgPool, tenant: Uuid) -> String {
    sqlx::query_scalar::<_, String>("SELECT name FROM tenants WHERE id = $1")
        .bind(tenant)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "CoreSwift CRM".to_string())
}

async fn contact_email(db: &PgPool, tenant: Uuid, contact_id: Uuid) -> Option<String> {
    sqlx::query_scalar::<_, Option<String>>(
        "SELECT email FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tenant)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .flatten()
    .map(|e| e.trim().to_string())
    .filter(|e| e.contains('@'))
}

/// The "your invoice is ready" email — plain text, one link to the customer page.
pub async fn email_customer_invoice(db: &PgPool, inv: &InvoiceRow) {
    let Some(email) = contact_email(db, inv.tenant_id, inv.contact_id).await else {
        return;
    };
    let business = tenant_name(db, inv.tenant_id).await;
    let subject = format!("Invoice {} from {}", inv.invoice_number, business);
    let balance = service::balance_cents(inv);
    let mut body = format!(
        "Hello,\n\n{} sent you invoice {} for {} — due {}.\n\nOpen it and pay: {}\n",
        business,
        inv.invoice_number,
        service::money(inv.total_cents, &inv.currency),
        service::date_label(inv.due_date),
        service::public_url(inv)
    );
    if inv.deposit_cents > 0 && inv.deposit_cents < inv.total_cents {
        body.push_str(&format!(
            "A deposit of {} is requested now; the balance of {} is due by the date above.\n",
            service::money(inv.deposit_cents, &inv.currency),
            service::money(inv.total_cents - inv.deposit_cents, &inv.currency)
        ));
    }
    if let Some(terms) = inv.terms.as_deref().filter(|t| !t.trim().is_empty()) {
        body.push_str(&format!("\nTerms: {}\n", terms.trim()));
    }
    body.push_str("\nThank you.\n");
    if let Err(e) = crate::email::send_plain_email(db, inv.tenant_id, &email, &subject, &body).await
    {
        tracing::warn!(to = %email, error = %e, "invoice email could not be queued");
    }
    let _ = balance;
}

/// The receipt email after a payment lands.
pub async fn email_receipt(
    db: &PgPool,
    inv: &InvoiceRow,
    payment: &PaymentRow,
    _actor_name: Option<&str>,
) {
    let Some(email) = contact_email(db, inv.tenant_id, inv.contact_id).await else {
        return;
    };
    let business = tenant_name(db, inv.tenant_id).await;
    let subject = format!(
        "Receipt for invoice {} — {}",
        inv.invoice_number,
        service::status_label(&inv.status)
    );
    let mut body = format!(
        "Hello,\n\nWe received {} ({}) against invoice {} from {}.\n\n{}\nView the invoice: {}\n\nThank you.\n",
        service::money(payment.amount_cents, &payment.currency),
        payment.kind,
        inv.invoice_number,
        business,
        if inv.status == "paid" {
            format!("Invoice {} is paid in full.", inv.invoice_number)
        } else {
            format!(
                "{} is still owed.",
                service::money(service::balance_cents(inv), &inv.currency)
            )
        },
        service::public_url(inv)
    );
    // Digital delivery (kanban t_134285b1, Card 6F): the SAME one receipt carries the private
    // download link. `claim_receipt_line` wins the one-time claim with a conditional UPDATE, so a
    // repeated webhook or a double-tapped Pay sends one receipt and one delivery.
    if inv.status == "paid" {
        if let Some(dl) = crate::invoices::delivery::claim_receipt_line(db, inv).await {
            body.push_str(&dl);
        }
    }
    if let Err(e) = crate::email::send_plain_email(db, inv.tenant_id, &email, &subject, &body).await
    {
        tracing::warn!(to = %email, error = %e, "invoice receipt email could not be queued");
    }
}

/// The pay-start guard: a body for the public pay arm must never carry a card field. Refused in
/// words before anything else is read (CoreSwift never receives, stores or logs a card number).
pub fn refuses_card_fields(body: &Value) -> Option<String> {
    const CARD_KEYS: [&str; 12] = [
        "card",
        "card_number",
        "cardnumber",
        "number",
        "cc_number",
        "cvv",
        "cvc",
        "cvv2",
        "expiry",
        "expiry_month",
        "exp_month",
        "pan",
    ];
    let obj = body.as_object()?;
    for k in obj.keys() {
        let lower = k.to_ascii_lowercase();
        if CARD_KEYS.contains(&lower.as_str()) {
            return Some(format!(
                "Card details go straight to the payment processor's own page — this form must not \
                 send '{k}'. Nothing was charged."
            ));
        }
    }
    if obj.contains_key("cardNumber") {
        return Some(
            "Card details go straight to the payment processor's own page — this form must not \
             send cardNumber. Nothing was charged."
                .to_string(),
        );
    }
    None
}

#[cfg(test)]
mod return_failure_tests {
    use super::*;

    #[test]
    fn a_declined_card_is_a_refusal_and_an_unanswered_call_is_ambiguous() {
        let declined = AppError::FailedDependency(
            "NMI refused the card (DECLINE). Nothing was charged.".to_string(),
        );
        assert_eq!(classify_return_failure(&declined), ReturnFailure::Refused);
        let no_key = AppError::ServiceUnavailable("NMI is not connected.".to_string());
        assert_eq!(classify_return_failure(&no_key), ReturnFailure::Refused);
        let transport =
            AppError::FailedDependency("NMI could not be reached just now (timeout).".to_string());
        assert_eq!(
            classify_return_failure(&transport),
            ReturnFailure::Unanswered
        );
        let their_500 =
            AppError::FailedDependency("NMI refused this payment (HTTP 500): oops.".to_string());
        assert_eq!(
            classify_return_failure(&their_500),
            ReturnFailure::Unanswered
        );
        let unknown = AppError::Internal("boom".to_string());
        assert_eq!(classify_return_failure(&unknown), ReturnFailure::Unanswered);
    }
}
