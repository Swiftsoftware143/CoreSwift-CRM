//! Payment links (David additions 1 + 2 to Card 6): a shareable checkout link per account.
//!
//! One link = a product (or a custom label) + an amount, a one/two/three step checkout, address
//! collection OFF / OPTIONAL / REQUIRED, an optional expiry and use limit, and the link's own
//! attribution (utm_source / utm_medium / utm_campaign / page_label). A paying stranger becomes a
//! contact (only when an email was entered), gets ONE invoice + ONE payment + ONE purchases row
//! (`checkout_steps` and `payment_link_id` on it), the product tag the purchase writer already
//! applies, and attribution on their contact. Card details never reach this app: the buyer is sent
//! to the processor's hosted page.
//!
//! Double-tap / repeat guard: a pending capture for the same link and buyer inside the reuse window
//! answers the SAME hosted page; the invoice + payment are created once.

use crate::errors::AppError;
use crate::invoices::service::{self, InvoiceRow, PaymentRow};
use crate::AppState;
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

pub const ADDRESS_MODES: [&str; 3] = ["off", "optional", "required"];
pub const STEPS_MIN: i16 = 1;
pub const STEPS_MAX: i16 = 3;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct LinkRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub code: String,
    pub label: String,
    pub description: Option<String>,
    pub product_id: Option<Uuid>,
    /// The product price row this link sells (Card 13); NULL for a free-form link.
    pub price_id: Option<Uuid>,
    /// The product option (variant) this link sells; NULL for the plain price.
    pub variant_id: Option<Uuid>,
    pub amount_cents: i64,
    pub currency: String,
    pub checkout_steps: i16,
    pub address_mode: String,
    pub expires_at: Option<DateTime<Utc>>,
    pub max_uses: Option<i32>,
    pub uses_count: i32,
    pub is_active: bool,
    pub utm_source: Option<String>,
    pub utm_medium: Option<String>,
    pub utm_campaign: Option<String>,
    pub page_label: Option<String>,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LinkInput {
    pub label: Option<String>,
    pub description: Option<String>,
    pub product_id: Option<Uuid>,
    pub amount_cents: Option<i64>,
    pub currency: Option<String>,
    pub checkout_steps: Option<i16>,
    pub address_mode: Option<String>,
    /// Expiry as a number of days from now, or an exact time.
    pub expires_in_days: Option<i64>,
    pub expires_at: Option<DateTime<Utc>>,
    pub max_uses: Option<i32>,
    pub is_active: Option<bool>,
    pub utm_source: Option<String>,
    pub utm_medium: Option<String>,
    pub utm_campaign: Option<String>,
    pub page_label: Option<String>,
}

fn clean(s: &str) -> String {
    crate::security::free_text::strip_nul(s.trim())
}

fn opt_text(v: &Option<String>) -> Option<String> {
    v.as_deref().map(clean).filter(|s| !s.trim().is_empty())
}

pub fn link_url(code: &str) -> String {
    format!("{}/buy/{}", service::PUBLIC_BASE_URL, code)
}

/// (state, sentence). `open` = the link can take a payment; anything else is a closed link with a
/// plain sentence the page shows instead of a dead checkout.
pub fn link_state(link: &LinkRow) -> (&'static str, Option<String>) {
    if !link.is_active {
        return (
            "closed",
            Some("This payment link is closed. Contact the person who sent it to you.".to_string()),
        );
    }
    if let Some(exp) = link.expires_at {
        if exp <= Utc::now() {
            return (
                "closed",
                Some(
                    "This payment link has expired. Contact the person who sent it to you."
                        .to_string(),
                ),
            );
        }
    }
    if let Some(max) = link.max_uses {
        if link.uses_count >= max {
            return (
                "closed",
                Some("This payment link has reached its limit. Contact the person who sent it to you.".to_string()),
            );
        }
    }
    ("open", None)
}

/// Why a product link is closed because of the PRODUCT (Card 13): an archived product takes no
/// new checkouts while existing purchases and subscriptions keep working; an internal item has no
/// public checkout at all. `None` = the product (if any) is fine.
pub async fn product_closed_message(db: &PgPool, link: &LinkRow) -> Option<String> {
    let pid = link.product_id?;
    let row: Option<(bool, String)> = sqlx::query_as(
        "SELECT is_active, visibility FROM products WHERE id = $1 AND tenant_id = $2",
    )
    .bind(pid)
    .bind(link.tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    match row {
        Some((false, _)) => Some(
            "This product has been archived, so this payment link is closed for new checkouts. \
             Purchases already made keep working."
                .to_string(),
        ),
        Some((true, v)) if v == "internal" => {
            Some("This item is internal, so it has no public checkout.".to_string())
        }
        _ => None,
    }
}

pub fn link_json(link: &LinkRow) -> Value {
    let (state, closed) = link_state(link);
    json!({
        "id": link.id,
        "label": link.label,
        "description": link.description,
        "product_id": link.product_id,
        "price_id": link.price_id,
        "variant_id": link.variant_id,
        "amount_cents": link.amount_cents,
        "currency": link.currency,
        "checkout_steps": link.checkout_steps,
        "address_mode": link.address_mode,
        "expires_at": link.expires_at,
        "max_uses": link.max_uses,
        "uses_count": link.uses_count,
        "is_active": link.is_active,
        "utm_source": link.utm_source,
        "utm_medium": link.utm_medium,
        "utm_campaign": link.utm_campaign,
        "page_label": link.page_label,
        "code": link.code,
        "public_url": link_url(&link.code),
        "state": state,
        "closed_message": closed,
        "created_at": link.created_at,
        "updated_at": link.updated_at,
    })
}

pub async fn create_link(
    db: &PgPool,
    tenant: Uuid,
    actor: Option<Uuid>,
    input: LinkInput,
) -> Result<LinkRow, AppError> {
    // A product defaults the label, amount and description; a custom link supplies its own.
    let mut label = opt_text(&input.label);
    let mut description = opt_text(&input.description);
    let mut amount_cents = input.amount_cents;
    let currency = input
        .currency
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_uppercase())
        .unwrap_or_else(|| "USD".to_string());
    if let Some(pid) = input.product_id {
        let prod: Option<(String, Option<String>, i64)> = sqlx::query_as(
            "SELECT name, note, price_cents FROM products WHERE id = $1 AND tenant_id = $2",
        )
        .bind(pid)
        .bind(tenant)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)?;
        let Some((pname, pnote, pprice)) = prod else {
            return Err(AppError::Validation(
                "That product does not exist in this account.".into(),
            ));
        };
        if label.is_none() {
            label = Some(pname);
        }
        if description.is_none() {
            description = pnote.filter(|s| !s.trim().is_empty());
        }
        if amount_cents.is_none() {
            amount_cents = Some(pprice);
        }
    }
    let label = label
        .ok_or_else(|| AppError::Validation("Give the link a name — or pick a product.".into()))?;
    let amount_cents = amount_cents.filter(|a| *a > 0).ok_or_else(|| {
        AppError::Validation("The link needs an amount more than zero, in cents.".into())
    })?;
    if amount_cents > 100_000_000 {
        return Err(AppError::Validation(
            "That amount is larger than a payment link may charge.".into(),
        ));
    }
    if currency.len() != 3 || !currency.chars().all(|c| c.is_ascii_alphabetic()) {
        return Err(AppError::Validation(
            "The currency must be a 3-letter code such as USD.".into(),
        ));
    }
    let steps = input.checkout_steps.unwrap_or(1);
    if !(STEPS_MIN..=STEPS_MAX).contains(&steps) {
        return Err(AppError::Validation(
            "Checkout steps must be 1, 2 or 3.".into(),
        ));
    }
    let address_mode = input
        .address_mode
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "off".to_string());
    if !ADDRESS_MODES.contains(&address_mode.as_str()) {
        return Err(AppError::Validation(
            "Address collection must be off, optional or required.".into(),
        ));
    }
    let expires_at = match (input.expires_at, input.expires_in_days) {
        (Some(t), _) => Some(t),
        (None, Some(d)) => {
            if !(1..=3650).contains(&d) {
                return Err(AppError::Validation(
                    "The expiry must be between 1 and 3650 days from now.".into(),
                ));
            }
            Some(Utc::now() + Duration::days(d))
        }
        (None, None) => None,
    };
    if let Some(t) = expires_at {
        if t <= Utc::now() {
            return Err(AppError::Validation(
                "The expiry is in the past, so the link would never work.".into(),
            ));
        }
    }
    if let Some(m) = input.max_uses {
        if m <= 0 || m > 1_000_000 {
            return Err(AppError::Validation(
                "The use limit must be between 1 and 1,000,000.".into(),
            ));
        }
    }
    let code = service::random_code();
    let row: LinkRow = sqlx::query_as(
        "INSERT INTO payment_links
            (tenant_id, code, label, description, product_id, amount_cents, currency,
             checkout_steps, address_mode, expires_at, max_uses, is_active,
             utm_source, utm_medium, utm_campaign, page_label, created_by)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17) RETURNING *",
    )
    .bind(tenant)
    .bind(&code)
    .bind(&label)
    .bind(&description)
    .bind(input.product_id)
    .bind(amount_cents)
    .bind(&currency)
    .bind(steps)
    .bind(&address_mode)
    .bind(expires_at)
    .bind(input.max_uses)
    .bind(input.is_active.unwrap_or(true))
    .bind(opt_text(&input.utm_source))
    .bind(opt_text(&input.utm_medium))
    .bind(opt_text(&input.utm_campaign))
    .bind(opt_text(&input.page_label))
    .bind(actor)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    Ok(row)
}

pub async fn list_links(db: &PgPool, tenant: Uuid) -> Result<Vec<LinkRow>, AppError> {
    sqlx::query_as::<_, LinkRow>(
        "SELECT * FROM payment_links WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT 300",
    )
    .bind(tenant)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)
}

pub async fn get_link(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<LinkRow, AppError> {
    sqlx::query_as::<_, LinkRow>("SELECT * FROM payment_links WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)?
        .ok_or_else(|| AppError::NotFound("Payment link not found".into()))
}

pub async fn find_by_code(db: &PgPool, code: &str) -> Result<Option<LinkRow>, AppError> {
    sqlx::query_as::<_, LinkRow>("SELECT * FROM payment_links WHERE code = $1")
        .bind(code)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)
}

/// Update a link (label, amount, steps, address collection, expiry, limit, active switch, UTM).
/// A link that has already been used keeps its amount: changing the price under a link people were
/// already sent would make the marketing page lie.
pub async fn update_link(
    db: &PgPool,
    tenant: Uuid,
    id: Uuid,
    input: LinkInput,
) -> Result<LinkRow, AppError> {
    let cur = get_link(db, tenant, id).await?;
    let label = match opt_text(&input.label) {
        Some(l) => l,
        None => cur.label.clone(),
    };
    let description = match &input.description {
        Some(s) => opt_text(&Some(s.clone())),
        None => cur.description.clone(),
    };
    let amount_cents = match input.amount_cents {
        Some(a) => {
            if a <= 0 {
                return Err(AppError::Validation(
                    "The link needs an amount more than zero, in cents.".into(),
                ));
            }
            if cur.uses_count > 0 && a != cur.amount_cents {
                return Err(AppError::Conflict(
                    "This link has already been paid once, so its amount is fixed. Create a new \
                     link for a different price."
                        .to_string(),
                ));
            }
            a
        }
        None => cur.amount_cents,
    };
    let steps = input.checkout_steps.unwrap_or(cur.checkout_steps);
    if !(STEPS_MIN..=STEPS_MAX).contains(&steps) {
        return Err(AppError::Validation(
            "Checkout steps must be 1, 2 or 3.".into(),
        ));
    }
    let address_mode = match input.address_mode.as_deref() {
        Some(m) => {
            let m = m.trim().to_ascii_lowercase();
            if !ADDRESS_MODES.contains(&m.as_str()) {
                return Err(AppError::Validation(
                    "Address collection must be off, optional or required.".into(),
                ));
            }
            m
        }
        None => cur.address_mode.clone(),
    };
    let expires_at = if input.expires_in_days.is_some() || input.expires_at.is_some() {
        match (input.expires_at, input.expires_in_days) {
            (Some(t), _) => Some(t),
            (None, Some(d)) => {
                if !(1..=3650).contains(&d) {
                    return Err(AppError::Validation(
                        "The expiry must be between 1 and 3650 days from now.".into(),
                    ));
                }
                Some(Utc::now() + Duration::days(d))
            }
            _ => cur.expires_at,
        }
    } else {
        cur.expires_at
    };
    let max_uses = input.max_uses.or(cur.max_uses);
    if let Some(m) = max_uses {
        if m <= 0 {
            return Err(AppError::Validation(
                "The use limit must be more than zero — deactivate the link instead.".into(),
            ));
        }
    }
    let utm = |new: &Option<String>, old: &Option<String>| match new {
        Some(_) => opt_text(new),
        None => old.clone(),
    };
    let row: LinkRow = sqlx::query_as(
        "UPDATE payment_links
            SET label = $3, description = $4, amount_cents = $5, checkout_steps = $6,
                address_mode = $7, expires_at = $8, max_uses = $9,
                is_active = COALESCE($10, is_active),
                utm_source = $11, utm_medium = $12, utm_campaign = $13, page_label = $14,
                updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2 RETURNING *",
    )
    .bind(id)
    .bind(tenant)
    .bind(&label)
    .bind(&description)
    .bind(amount_cents)
    .bind(steps)
    .bind(&address_mode)
    .bind(expires_at)
    .bind(max_uses)
    .bind(input.is_active)
    .bind(utm(&input.utm_source, &cur.utm_source))
    .bind(utm(&input.utm_medium, &cur.utm_medium))
    .bind(utm(&input.utm_campaign, &cur.utm_campaign))
    .bind(utm(&input.page_label, &cur.page_label))
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    Ok(row)
}

/// Delete a link that was never used; a used link is deactivated, never deleted (its purchases
/// point at it).
pub async fn delete_link(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<(), AppError> {
    let cur = get_link(db, tenant, id).await?;
    if cur.uses_count > 0 {
        return Err(AppError::Conflict(
            "This link has taken payments, so it cannot be deleted — turn it off instead."
                .to_string(),
        ));
    }
    let used: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM purchases WHERE tenant_id = $1 AND payment_link_id = $2)",
    )
    .bind(tenant)
    .bind(id)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    if used {
        return Err(AppError::Conflict(
            "This link is tied to a purchase, so it cannot be deleted — turn it off instead."
                .to_string(),
        ));
    }
    sqlx::query("DELETE FROM payment_links WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(db)
        .await
        .map_err(AppError::Database)?;
    Ok(())
}

// ── The public checkout ─────────────────────────────────────────────────────────────────────────

/// What a buyer typed on the link's checkout. No card field exists on this struct on purpose —
/// `deny_unknown_fields` turns a card-shaped key into a 400 naming the key.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkBuyer {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub address_line1: Option<String>,
    #[serde(default)]
    pub address_line2: Option<String>,
    #[serde(default)]
    pub city: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub postal_code: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    /// What step the buyer pressed Pay on (recorded for support; the server validates the fields).
    #[serde(default)]
    pub step: Option<i16>,
    /// The discount code the buyer typed on the checkout. Only the CODE travels: the server
    /// looks it up, prices it and writes the discount (the browser never sends an amount).
    #[serde(default)]
    pub coupon_code: Option<String>,
    /// The order bumps the buyer TICKED on the pay step. Only the offer ids travel: the server
    /// checks each one belongs to this link and prices it from the offer row (kanban t_2cfbb71f).
    #[serde(default)]
    pub bump_ids: Vec<Uuid>,
    /// The affiliate code the buyer carried to the checkout (kanban t_7ed58583, Card 6E): the
    /// tracked link `/a/<code>` puts it on the page and the page sends it with the form. Only
    /// the CODE travels: the server resolves it to this workspace's affiliate and records the
    /// attribution on the invoice — an unknown or switched-off code is no attribution, never a
    /// refused sale.
    #[serde(default)]
    pub affiliate_code: Option<String>,
    /// The marketing checkbox on the checkout (kanban t_c794675f, Card 14): a SEPARATE box,
    /// unchecked by default. Recorded in the consent log exactly as it was left — buying never
    /// signs anyone up for marketing.
    #[serde(default)]
    pub marketing_opt_in: Option<bool>,
}

fn non_empty(v: &Option<String>) -> Option<String> {
    v.as_deref().map(clean).filter(|s| !s.is_empty())
}

/// A plain email check: one @, something either side, a dot in the domain, no spaces.
pub fn email_ok(raw: &str) -> bool {
    let e = raw.trim();
    if e.is_empty() || e.len() > 254 || e.contains(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = e.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

pub fn phone_ok(raw: &str) -> bool {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    (10..=15).contains(&digits.len())
}

pub fn postal_ok(raw: &str) -> bool {
    let s = raw.trim();
    let len = s.chars().count();
    (3..=12).contains(&len)
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-')
}

/// Validate the buyer's answers for a link. Refuses a missing required field with a plain sentence
/// on that step, before anything is charged.
pub fn validate_buyer(link: &LinkRow, b: &LinkBuyer) -> Result<(String, String), AppError> {
    let email = non_empty(&b.email).unwrap_or_default();
    if email.is_empty() {
        return Err(AppError::Validation(
            "Enter your email address so we can send your receipt.".into(),
        ));
    }
    if !email_ok(&email) {
        return Err(AppError::Validation(
            "Enter a valid email address, like name@example.com.".into(),
        ));
    }
    let name = non_empty(&b.name).unwrap_or_default();
    if name.is_empty() {
        return Err(AppError::Validation("Enter your name.".into()));
    }
    if name.chars().count() > 120 {
        return Err(AppError::Validation("That name is too long.".into()));
    }
    if let Some(phone) = non_empty(&b.phone) {
        if !phone_ok(&phone) {
            return Err(AppError::Validation(
                "Enter a valid phone number (10 digits or more).".into(),
            ));
        }
    }
    if let Some(zip) = non_empty(&b.postal_code) {
        if !postal_ok(&zip) {
            return Err(AppError::Validation("Enter a valid postal code.".into()));
        }
    }
    if link.address_mode == "required" {
        let required: [(&str, Option<String>); 5] = [
            ("address line 1", non_empty(&b.address_line1)),
            ("city", non_empty(&b.city)),
            ("state or region", non_empty(&b.state)),
            ("postal code", non_empty(&b.postal_code)),
            ("country", non_empty(&b.country)),
        ];
        for (field, value) in required {
            if value.is_none() {
                return Err(AppError::Validation(format!("Enter the {field}.")));
            }
        }
    }
    Ok((email.to_lowercase(), name))
}

fn split_name(full: &str) -> (String, String) {
    let trimmed = full.trim();
    if trimmed.is_empty() {
        return ("Customer".to_string(), String::new());
    }
    match trimmed.find(' ') {
        Some(space) => (
            trimmed[..space].trim().to_string(),
            trimmed[space + 1..].trim().to_string(),
        ),
        None => (trimmed.to_string(), String::new()),
    }
}

/// Find the buyer by email in this account, or create the contact (only ever with an email). The
/// address fields typed at checkout are written onto that contact, never a throwaway record.
pub async fn ensure_buyer_contact(
    db: &PgPool,
    tenant: Uuid,
    b: &LinkBuyer,
    email: &str,
    name: &str,
) -> Result<Uuid, AppError> {
    let (first, last) = split_name(name);
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(trim(COALESCE(email, ''))) = $2
          ORDER BY created_at ASC LIMIT 1",
    )
    .bind(tenant)
    .bind(email)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let contact_id = match existing {
        Some(id) => {
            // Fill what the buyer just typed; never blank out what the account already holds.
            sqlx::query(
                "UPDATE contacts
                    SET phone = COALESCE($3, phone),
                        address_line1 = COALESCE($4, address_line1),
                        address_line2 = COALESCE($5, address_line2),
                        city = COALESCE($6, city),
                        state = COALESCE($7, state),
                        postal_code = COALESCE($8, postal_code),
                        country = COALESCE($9, country),
                        updated_at = NOW()
                  WHERE id = $1 AND tenant_id = $2",
            )
            .bind(id)
            .bind(tenant)
            .bind(non_empty(&b.phone))
            .bind(non_empty(&b.address_line1))
            .bind(non_empty(&b.address_line2))
            .bind(non_empty(&b.city))
            .bind(non_empty(&b.state))
            .bind(non_empty(&b.postal_code))
            .bind(non_empty(&b.country))
            .execute(db)
            .await
            .map_err(AppError::Database)?;
            id
        }
        None => {
            let id = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO contacts
                    (id, tenant_id, first_name, last_name, email, phone, address_line1,
                     address_line2, city, state, postal_code, country, is_active)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,true)",
            )
            .bind(id)
            .bind(tenant)
            .bind(&first)
            .bind(&last)
            .bind(email)
            .bind(non_empty(&b.phone))
            .bind(non_empty(&b.address_line1))
            .bind(non_empty(&b.address_line2))
            .bind(non_empty(&b.city))
            .bind(non_empty(&b.state))
            .bind(non_empty(&b.postal_code))
            .bind(non_empty(&b.country))
            .execute(db)
            .await
            .map_err(AppError::Database)?;
            let _ = crate::contacts::source::record(db, tenant, id, "Purchase").await;
            id
        }
    };
    Ok(contact_id)
}

pub struct LinkCheckout {
    pub invoice: InvoiceRow,
    pub payment_id: Uuid,
    pub redirect_url: String,
    pub reused: bool,
}

/// Start the checkout for a link: contact, invoice (sent), pending payment and the processor's
/// hosted page. One press (and a double press) answers ONE charge.
pub async fn start_link_checkout(
    state: &AppState,
    link: &LinkRow,
    buyer: &LinkBuyer,
) -> Result<LinkCheckout, AppError> {
    let (state_label, closed) = link_state(link);
    if state_label != "open" {
        return Err(AppError::Conflict(
            closed.unwrap_or_else(|| "This payment link is closed.".to_string()),
        ));
    }
    // Card 13: an archived product takes no NEW checkouts (its purchases and subscriptions keep
    // working); an internal item has no public checkout.
    if let Some(msg) = product_closed_message(&state.db, link).await {
        return Err(AppError::Conflict(msg));
    }
    let (email, name) = validate_buyer(link, buyer)?;
    let contact_id = ensure_buyer_contact(&state.db, link.tenant_id, buyer, &email, &name).await?;

    // Serialize per link: two presses cannot both mint an invoice.
    let mut tx = state.db.begin().await.map_err(AppError::Database)?;
    sqlx::query("SELECT id FROM payment_links WHERE id = $1 FOR UPDATE")
        .bind(link.id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::Database)?;

    // The bumps the buyer ticked: each must be an active bump offer of THIS link, priced by the
    // server from the offer row. Their money joins the same invoice, so one charge covers both.
    let bumps =
        crate::invoices::offers::resolve_bumps(&mut tx, link.tenant_id, link.id, &buyer.bump_ids)
            .await?;
    let bump_total: i64 = bumps.iter().map(|b| b.price_cents).sum();
    let bump_ids: Vec<Uuid> = bumps.iter().map(|b| b.id).collect();

    // The code the buyer typed, in its stored form. A press without a code and a press with one
    // must never share a pending hosted page, so the reuse lookup matches on the code too — and
    // on the bumps ticked: a different tick-box set is a different checkout.
    let want_coupon: Option<String> = buyer
        .coupon_code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_uppercase());

    // The affiliate code the buyer carried: resolved here, inside the checkout's transaction, to an
    // active affiliate of THIS workspace (the code itself is a touch when none was clicked inside
    // the window). No code / unknown code = no attribution and the checkout runs as normal.
    let attribution: Option<(Uuid, String)> = crate::invoices::affiliates::resolve_checkout_code(
        &mut tx,
        link.tenant_id,
        buyer.affiliate_code.as_deref(),
        link.id,
        &link_url(&link.code),
    )
    .await?;
    let want_affiliate: Option<String> = attribution.as_ref().map(|(_, c)| c.clone());

    // A pending capture for this link and buyer inside the reuse window: same hosted page. The
    // affiliate code is part of the match: a press without a code and a press with one are two
    // different checkouts (one carries an affiliate, the other does not).
    let pending: Option<(Uuid, String, Uuid)> = sqlx::query_as(
        "SELECT p.id, p.hosted_url, i.id FROM invoice_payments p
           JOIN invoices i ON i.id = p.invoice_id AND i.tenant_id = p.tenant_id
          WHERE i.tenant_id = $1 AND i.payment_link_id = $2 AND i.contact_id = $3
            AND p.status = 'pending' AND p.hosted_url IS NOT NULL
            AND p.created_at > now() - make_interval(mins => $4)
            AND i.coupon_code IS NOT DISTINCT FROM $5
            AND (SELECT count(*) FROM invoice_items ii
                  WHERE ii.invoice_id = i.id AND ii.tenant_id = i.tenant_id
                    AND ii.checkout_offer_id IS NOT NULL) = $6
            AND NOT EXISTS (SELECT 1 FROM invoice_items ii
                  WHERE ii.invoice_id = i.id AND ii.tenant_id = i.tenant_id
                    AND ii.checkout_offer_id IS NOT NULL
                    AND NOT (ii.checkout_offer_id = ANY($7)))
            AND i.affiliate_code IS NOT DISTINCT FROM $8
          ORDER BY p.created_at DESC LIMIT 1",
    )
    .bind(link.tenant_id)
    .bind(link.id)
    .bind(contact_id)
    .bind(service::PENDING_REUSE_MINUTES as i32)
    .bind(&want_coupon)
    .bind(bump_ids.len() as i64)
    .bind(&bump_ids)
    .bind(&want_affiliate)
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    if let Some((payment_id, url, invoice_id)) = pending {
        tx.commit().await.map_err(AppError::Database)?;
        let invoice = service::get_invoice(&state.db, link.tenant_id, invoice_id).await?;
        return Ok(LinkCheckout {
            invoice,
            payment_id,
            redirect_url: url,
            reused: true,
        });
    }

    // STOCK (kanban t_c794675f, Card 14): reserve one unit here, inside the checkout's own
    // transaction. The UPDATE is guarded on stock_remaining > 0, so two buyers racing for the last
    // unit are serialized by Postgres: the loser's UPDATE matches no row and the checkout is
    // refused BEFORE any invoice, payment or money. NULL = stock not tracked, and nothing changes.
    if let Some(pid) = link.product_id {
        let reserved: Option<Option<i32>> = sqlx::query_scalar(
            "UPDATE products
                SET stock_remaining = CASE WHEN stock_remaining IS NULL THEN NULL
                                           ELSE stock_remaining - 1 END
              WHERE id = $1 AND tenant_id = $2
                AND (stock_remaining IS NULL OR stock_remaining > 0)
              RETURNING stock_remaining",
        )
        .bind(pid)
        .bind(link.tenant_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(AppError::Database)?;
        if reserved.is_none() {
            // Sold out between the page loading and the press: nothing was written.
            tx.rollback().await.ok();
            return Err(AppError::Conflict(
                "That item just sold out — there are none left in stock.".to_string(),
            ));
        }
    }

    // The code is locked, checked and priced INSIDE this transaction: a second buyer racing the
    // last use waits on this lock, then reads the new count and is refused before any money moves.
    let coupon_use: Option<crate::invoices::coupons::LockedCoupon> = match want_coupon.as_deref() {
        Some(raw) => {
            let scope = crate::invoices::coupons::PriceScope::Link {
                amount_cents: link.amount_cents,
                currency: &link.currency,
                product_id: link.product_id,
            };
            Some(
                crate::invoices::coupons::lock_and_price(
                    &mut tx,
                    link.tenant_id,
                    raw,
                    scope,
                    Some(&email),
                    None,
                )
                .await?,
            )
        }
        None => None,
    };
    let discount_cents = coupon_use.as_ref().map(|u| u.discount_cents).unwrap_or(0);
    // The invoice's subtotal is the link's own item PLUS every bump ticked; the code discounts the
    // link's amount (it was priced against it), so the total is subtotal − discount.
    let subtotal_cents = link.amount_cents + bump_total;
    let total_cents = (subtotal_cents - discount_cents).max(0);
    let number = service::next_invoice_number(&mut tx, link.tenant_id)
        .await
        .map_err(AppError::Database)?;
    let code = service::random_code();
    let invoice: InvoiceRow = sqlx::query_as(
        "INSERT INTO invoices
            (id, tenant_id, contact_id, payment_link_id, invoice_number, status, source, currency,
             discount_cents, subtotal_cents, tax_cents, total_cents, deposit_cents, coupon_id,
             coupon_code, affiliate_id, affiliate_code, public_code, due_date, sent_at)
         VALUES ($1,$2,$3,$4,$5,'sent','payment_link',$6,$7,$8,0,$9,0,$10,$11,$12,$13,$14,CURRENT_DATE,NOW())
         RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(link.tenant_id)
    .bind(contact_id)
    .bind(link.id)
    .bind(&number)
    .bind(&link.currency)
    .bind(discount_cents)
    .bind(subtotal_cents)
    .bind(total_cents)
    .bind(coupon_use.as_ref().map(|u| u.coupon.id))
    .bind(coupon_use.as_ref().map(|u| u.coupon.code.clone()))
    .bind(attribution.as_ref().map(|(id, _)| *id))
    .bind(attribution.as_ref().map(|(_, c)| c.clone()))
    .bind(&code)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    sqlx::query(
        "INSERT INTO invoice_items
            (tenant_id, invoice_id, position, product_id, name, description, quantity_milli,
             unit_price_cents, line_total_cents)
         VALUES ($1,$2,0,$3,$4,$5,1000,$6,$6)",
    )
    .bind(link.tenant_id)
    .bind(invoice.id)
    .bind(link.product_id)
    .bind(&link.label)
    .bind(&link.description)
    .bind(link.amount_cents)
    .execute(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    // Every ticked bump: its own line on THIS invoice, so the same single charge covers it.
    crate::invoices::offers::add_bump_items(&mut tx, link.tenant_id, invoice.id, &bumps).await?;
    let _ = sqlx::query(
        "INSERT INTO invoice_events (tenant_id, invoice_id, kind, message, detail)
         VALUES ($1,$2,'created','Created by payment link',$3) ON CONFLICT DO NOTHING",
    )
    .bind(link.tenant_id)
    .bind(invoice.id)
    .bind(json!({ "payment_link_id": link.id, "checkout_steps": link.checkout_steps }))
    .execute(&mut *tx)
    .await;
    if let Some(locked) = &coupon_use {
        crate::invoices::coupons::spend(
            &mut tx,
            link.tenant_id,
            locked,
            invoice.id,
            Some(contact_id),
            &email,
            total_cents,
        )
        .await?;
        let _ = sqlx::query(
            "INSERT INTO invoice_events (tenant_id, invoice_id, kind, message, detail)
             VALUES ($1,$2,'note',$3,$4)",
        )
        .bind(link.tenant_id)
        .bind(invoice.id)
        .bind(format!(
            "Discount code {} applied — {} off ({} before, {} to pay)",
            locked.coupon.code,
            service::money(locked.discount_cents, &link.currency),
            service::money(link.amount_cents, &link.currency),
            service::money(total_cents, &link.currency)
        ))
        .bind(json!({
            "coupon_id": locked.coupon.id,
            "code": locked.coupon.code,
            "discount_cents": locked.discount_cents,
            "pre_discount_cents": link.amount_cents,
            "total_cents": total_cents
        }))
        .execute(&mut *tx)
        .await;
    }
    tx.commit().await.map_err(AppError::Database)?;

    if let Some(locked) = &coupon_use {
        crate::invoices::coupons::fire_coupon_applied(
            &state.db,
            link.tenant_id,
            contact_id,
            &locked.coupon,
        )
        .await;
    }

    // The same ONE connector an invoice page uses. A double press that slipped past the reuse
    // query is still guarded by the one-pending-charge index inside start_charge.
    let started =
        crate::invoices::payments::start_charge(state, link.tenant_id, &invoice, total_cents)
            .await?;
    Ok(LinkCheckout {
        invoice,
        payment_id: started.payment_id,
        redirect_url: started.redirect_url,
        reused: started.reused,
    })
}

/// After a payment-link sale committed: the contact carries the link's attribution (when they have
/// none), the product tag the purchase writer stamps (`<Product> Customer`, prospect removed) and
/// the Purchase source.
pub async fn after_link_sale(
    db: &PgPool,
    tenant: Uuid,
    link_id: Uuid,
    contact_id: Uuid,
    inv: &InvoiceRow,
) {
    let link: Option<LinkRow> = sqlx::query_as::<_, LinkRow>(
        "SELECT * FROM payment_links WHERE id = $1 AND tenant_id = $2",
    )
    .bind(link_id)
    .bind(tenant)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    if let Some(link) = &link {
        let has_attr: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM contact_attribution WHERE tenant_id = $1 AND contact_id = $2)",
        )
        .bind(tenant)
        .bind(contact_id)
        .fetch_one(db)
        .await
        .unwrap_or(false);
        if !has_attr
            && (link.utm_source.is_some()
                || link.utm_medium.is_some()
                || link.utm_campaign.is_some())
        {
            let fallback = link_url(&link.code);
            let landing = link
                .page_label
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(fallback.as_str());
            let _ = sqlx::query(
                "INSERT INTO contact_attribution
                    (tenant_id, contact_id, utm_source, utm_medium, utm_campaign, landing_url)
                 VALUES ($1,$2,$3,$4,$5,$6)
                 ON CONFLICT (tenant_id, contact_id) DO NOTHING",
            )
            .bind(tenant)
            .bind(contact_id)
            .bind(&link.utm_source)
            .bind(&link.utm_medium)
            .bind(&link.utm_campaign)
            .bind(landing)
            .execute(db)
            .await;
        }
        // The tag a purchase writer stamps: "<Product> Customer" and clear "<Product> Prospect".
        let product_name = crate::invoices::service::label_of(db, inv).await;
        let tag_name = format!("{} Customer", product_name);
        if let Ok(normalized) = crate::security::tag_name::normalize_or_validation(&tag_name) {
            if let Ok(tag_id) = get_or_create_tag(db, tenant, &normalized).await {
                let _ = crate::contacts::source::apply_tag(db, tenant, contact_id, tag_id).await;
            }
            if let Ok(prospect) = crate::security::tag_name::normalize_or_validation(&format!(
                "{product_name} Prospect"
            )) {
                let removed = sqlx::query(
                    "DELETE FROM tag_assignments ta USING tags t
                      WHERE ta.tag_id = t.id AND ta.tenant_id = $1 AND t.tenant_id = $1
                        AND ta.entity_type = 'contact' AND ta.entity_id = $2
                        AND lower(t.name) = lower($3)",
                )
                .bind(tenant)
                .bind(contact_id)
                .bind(&prospect)
                .execute(db)
                .await
                .map(|r| r.rows_affected())
                .unwrap_or(0);
                if removed > 0 {
                    crate::lists::evaluator::refresh_dynamic_lists(db, tenant).await;
                }
            }
        }
        let _ = crate::contacts::source::record(db, tenant, contact_id, "Purchase").await;
    }
}

async fn get_or_create_tag(db: &PgPool, tenant_id: Uuid, name: &str) -> Result<Uuid, AppError> {
    let existing: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM tags WHERE tenant_id = $1 AND name = $2 LIMIT 1")
            .bind(tenant_id)
            .bind(name)
            .fetch_optional(db)
            .await
            .map_err(AppError::Database)?;
    if let Some(id) = existing {
        return Ok(id);
    }
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO tags (id, tenant_id, name, color, is_active) VALUES ($1,$2,$3,'#6366F1',true)
         ON CONFLICT (tenant_id, name) DO NOTHING",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(name)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    let got: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM tags WHERE tenant_id = $1 AND name = $2 LIMIT 1")
            .bind(tenant_id)
            .bind(name)
            .fetch_optional(db)
            .await
            .map_err(AppError::Database)?;
    got.ok_or_else(|| AppError::Internal("the product tag could not be created".into()))
}

/// Public JSON for the /buy/:code page: the link as the buyer may see it (no account internals).
pub fn public_link_json(link: &LinkRow, business: &str) -> Value {
    let (state, closed) = link_state(link);
    json!({
        "business": business,
        "label": link.label,
        "description": link.description,
        "amount_cents": link.amount_cents,
        "currency": link.currency,
        "checkout_steps": link.checkout_steps,
        "address_mode": link.address_mode,
        "state": state,
        "closed_message": closed,
    })
}

/// The payment row of a link checkout (for the public "thank you" read-back).
pub async fn payment_status_of(db: &PgPool, invoice_id: Uuid) -> Option<String> {
    let p: Option<PaymentRow> = sqlx::query_as::<_, PaymentRow>(
        "SELECT * FROM invoice_payments WHERE invoice_id = $1 AND kind = 'processor'
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(invoice_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    p.map(|p| p.status)
}
