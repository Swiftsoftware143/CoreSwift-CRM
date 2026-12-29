//! The "Money left on the table" report (kanban t_8b1f5c98): four groups of people the account is
//! leaving money on, built from live records every time the screen is opened.
//!
//! ## The groups, in the order that decides who is listed where
//! 1. **Unpaid invoices** — an invoice past its due date with money still owed (the `invoices`
//!    table when this build has one — Card 6 owns that table's spelling; the rows are read as JSON
//!    so a different column name cannot break the report).
//! 2. **Open quotes** — sent and not accepted, or expired in the last 90 days (the `quotes` table
//!    when this build has one — Card 4).
//! 3. **Stalled deals** — an OPEN opportunity with no activity for 30 days.
//! 4. **Quiet leads** — no activity for 60 days and never bought — a labelled ESTIMATE only.
//!
//! A person is listed ONCE, in the FIRST group that fits. Nothing is added together across groups:
//! each group carries its own total per currency, and the quiet-lead estimate is shown only when
//! the account's own last 12 months hold at least 10 won deals AND 30 closed deals.
//!
//! ## "Activity" is one definition
//! The contact's most recent touch of any kind — the same list `lists::evaluator::last_activity`
//! reads (last contacted, a message sent, an email event, a reply in the shared inbox, a link
//! click, a deal touched) extended with what the call list and bookings record (a call result, a
//! booking) and a purchase. An email OPEN is never a touch: it is `outbound_messages.opened_at`
//! and it is deliberately not in the list.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::errors::AppError;
use crate::next_step::service::{
    json_dollars_as_cents, json_number_as_cents, money_label, table_columns,
};
use crate::AppState;

/// A deal with no activity for this many days is "stalled".
const STALLED_DAYS: i64 = 30;
/// A lead with no activity for this many days (and no purchase) is "quiet".
const QUIET_DAYS: i64 = 60;
/// Quotes sent (or expired) outside this window are history, not money on the table.
const QUOTE_WINDOW_DAYS: i64 = 90;
/// The estimate is shown only from a sample this big — both arms must hold.
const ESTIMATE_MIN_WON: i64 = 10;
const ESTIMATE_MIN_CLOSED: i64 = 30;
/// The operator agent whose draft queue a "Create follow-up" message waits in (`next_step` — the
/// contact follow-up vocabulary this CRM already has). Nothing sends until Approve in Approvals.
const AGENT_SLUG: &str = "next_step";

struct GroupDef {
    key: &'static str,
    label: &'static str,
    rule: &'static str,
}

/// The order here IS the precedence: the first group that fits owns the person.
const GROUPS: [GroupDef; 4] = [
    GroupDef {
        key: "unpaid_invoices",
        label: "Unpaid invoices",
        rule: "Past the due date — the amount still owed",
    },
    GroupDef {
        key: "open_quotes",
        label: "Open quotes",
        rule: "Sent and not accepted, or expired in the last 90 days — the quote total",
    },
    GroupDef {
        key: "stalled_deals",
        label: "Stalled deals",
        rule: "Open with no activity for 30 days — the deal value",
    },
    GroupDef {
        key: "quiet_leads",
        label: "Quiet leads",
        rule: "No activity for 60 days, never bought — estimate only",
    },
];

/// One person worth a follow-up, as the group that owns them sees them.
#[derive(Debug, Clone)]
struct Candidate {
    contact_id: Uuid,
    amount_cents: Option<i64>,
    currency: String,
    detail: String,
    reference: Option<String>,
    since: Option<NaiveDate>,
    days: i64,
    expired: bool,
    last_touch: Option<DateTime<Utc>>,
}

/// The contact fields every group row carries, plus the two flags the screen needs: whether an
/// email draft can be made at all (`can_email`), and whether the person asked not to be contacted.
#[derive(Debug, sqlx::FromRow)]
struct ContactTouch {
    id: Uuid,
    name: Option<String>,
    email: Option<String>,
    phone: Option<String>,
    created_at: DateTime<Utc>,
    is_active: bool,
    last_touch: Option<DateTime<Utc>>,
    bought: bool,
}

#[derive(Debug, sqlx::FromRow)]
struct OpenDealRow {
    contact_id: Option<Uuid>,
    name: String,
    value: f64,
    currency: String,
    last_activity_at: DateTime<Utc>,
    note_at: Option<DateTime<Utc>>,
    stage_name: String,
}

#[derive(Debug, sqlx::FromRow)]
struct ClosedRow {
    currency: String,
    won: i64,
    lost: i64,
    won_value: f64,
}

/// The verdict on the quiet-lead estimate, kept as a value so the rule is unit-tested on numbers.
#[derive(Debug, Clone, PartialEq)]
struct Estimate {
    eligible: bool,
    won: i64,
    closed: i64,
    avg_won_cents: Option<i64>,
    win_rate: Option<f64>,
    currency: Option<String>,
    amount_cents: Option<i64>,
    sentence: String,
}

// ── the report ──────────────────────────────────────────────────────────────────────────────

pub async fn report(state: &AppState, tenant: Uuid) -> Result<Value, AppError> {
    let db = &state.db;
    let now = Utc::now();
    let today = now.date_naive();

    let contacts = load_contacts(db, tenant).await?;
    let by_id: HashMap<Uuid, &ContactTouch> = contacts.iter().map(|c| (c.id, c)).collect();
    let suppressed = load_suppressed(db, tenant).await?;

    let mut notes: Vec<String> = Vec::new();

    // 1. unpaid invoices (reads `invoices` when this build has one)
    let (invoices_here, invoice_rows) = invoice_candidates(db, tenant, today).await?;
    if !invoices_here {
        notes.push(
            "Invoices are not part of this CRM yet, so the unpaid-invoices group is empty — nothing \
             was invented."
                .to_string(),
        );
    }

    // 2. open quotes (reads `quotes` when this build has one)
    let (quotes_here, quote_rows) = quote_candidates(db, tenant, today).await?;
    if !quotes_here {
        notes.push(
            "Quotes are not part of this CRM yet, so the open-quotes group is empty — nothing was \
             invented."
                .to_string(),
        );
    }

    // 3. stalled deals
    let (deal_rows, deals_without_contact) = deal_candidates(db, tenant, &by_id, now).await?;
    if deals_without_contact > 0 {
        notes.push(format!(
            "{deals_without_contact} open deal(s) name no contact, so they are not on this list — \
             attach a person to the deal and it will appear."
        ));
    }

    // 4. quiet leads
    let quiet_rows = quiet_candidates(&contacts, now);

    // Retired contacts (merged away / switched off) are nobody's lead.
    let raw = [invoice_rows, quote_rows, deal_rows, quiet_rows];
    let mut dropped_retired = 0i64;
    let kept: Vec<Vec<Candidate>> = raw
        .into_iter()
        .map(|rows| {
            rows.into_iter()
                .filter(|c| {
                    let live = matches!(by_id.get(&c.contact_id), Some(ct) if ct.is_active);
                    if !live {
                        dropped_retired += 1;
                    }
                    live
                })
                .collect()
        })
        .collect();

    let (chosen, dropped_elsewhere) = assign_groups(kept);

    let mut groups_json: Vec<Value> = Vec::new();
    let mut quiet_count = 0i64;
    for (i, g) in GROUPS.iter().enumerate() {
        let mut rows = chosen[i].clone();
        sort_rows(&mut rows, &by_id);
        let (total_cents, currency, totals) = group_totals(&rows);
        if g.key == "quiet_leads" {
            quiet_count = rows.len() as i64;
        }
        let available = match g.key {
            "unpaid_invoices" => invoices_here,
            "open_quotes" => quotes_here,
            _ => true,
        };
        let rows_json: Vec<Value> = rows
            .iter()
            .map(|c| row_json(c, by_id.get(&c.contact_id).copied(), &suppressed))
            .collect();
        let note = if !available {
            Some(format!(
                "{} are not part of this CRM yet — this group is empty and nothing was invented.",
                if g.key == "unpaid_invoices" {
                    "Invoices"
                } else {
                    "Quotes"
                }
            ))
        } else if rows_json.is_empty() {
            Some("Nobody is in this group right now.".to_string())
        } else {
            None
        };
        groups_json.push(json!({
            "key": g.key,
            "label": g.label,
            "rule": g.rule,
            "available": available,
            "count": rows_json.len(),
            "total_cents": total_cents,
            "currency": currency,
            "totals": totals,
            "rows": rows_json,
            "note": note,
        }));
    }

    // The estimate: the account's own last 12 months, never a number made up from too few deals.
    let closed = closed_rows(db, tenant).await?;
    let est = estimate(quiet_count, &closed);

    // What fell off the list because a higher group already owned the person (transparency only).
    let dropped: Vec<Value> = GROUPS
        .iter()
        .enumerate()
        .filter(|(i, _)| dropped_elsewhere[*i] > 0)
        .map(|(i, g)| json!({"group": g.key, "already_listed_above": dropped_elsewhere[i]}))
        .collect();

    Ok(json!({
        "as_of": today.format("%Y-%m-%d").to_string(),
        "generated_at": now.to_rfc3339(),
        "groups": groups_json,
        "estimate": {
            "group": "quiet_leads",
            "eligible": est.eligible,
            "won_deals_12m": est.won,
            "closed_deals_12m": est.closed,
            "min_won_deals": ESTIMATE_MIN_WON,
            "min_closed_deals": ESTIMATE_MIN_CLOSED,
            "avg_won_cents": est.avg_won_cents,
            "win_rate": est.win_rate,
            "currency": est.currency,
            "quiet_leads": quiet_count,
            "amount_cents": est.amount_cents,
            "amount_label": est.amount_cents.map(|c| money_label(c, est.currency.as_deref().unwrap_or("USD"))),
            "sentence": est.sentence,
        },
        "left_off": {
            "retired_contacts": dropped_retired,
            "deals_without_contact": deals_without_contact,
            "already_listed_above": dropped,
        },
        "notes": notes,
    }))
}

// ── the four candidate sets ─────────────────────────────────────────────────────────────────

/// Contacts of this account with their most recent touch and whether they ever bought.
async fn load_contacts(db: &PgPool, tenant: Uuid) -> Result<Vec<ContactTouch>, AppError> {
    let rows = sqlx::query_as::<_, ContactTouch>(
        "SELECT c.id,
                NULLIF(btrim(concat_ws(' ', c.first_name, c.last_name)), '') AS name,
                c.email,
                c.phone,
                c.created_at,
                COALESCE(c.is_active, true) AS is_active,
                GREATEST(
                    c.last_contacted_at,
                    (SELECT max(m.sent_at) FROM outbound_messages m
                      WHERE m.tenant_id = c.tenant_id AND m.contact_id = c.id),
                    (SELECT max(pm.received_at) FROM private_email_messages pm
                      WHERE pm.tenant_id = c.tenant_id AND c.email IS NOT NULL
                        AND lower(pm.from_address) = lower(c.email)),
                    (SELECT max(ee.occurred_at) FROM email_events ee
                      WHERE ee.tenant_id = c.tenant_id AND c.email IS NOT NULL
                        AND lower(ee.address) = lower(c.email)),
                    (SELECT max(lc.clicked_at) FROM link_clicks lc
                      WHERE lc.tenant_id = c.tenant_id AND lc.contact_id = c.id),
                    (SELECT max(o.last_activity_at) FROM opportunities o
                      WHERE o.tenant_id = c.tenant_id AND o.contact_id = c.id),
                    (SELECT max(da.created_at) FROM deal_activities da
                      JOIN opportunities o2
                        ON o2.id = da.opportunity_id AND o2.tenant_id = da.tenant_id
                      WHERE da.tenant_id = c.tenant_id AND o2.contact_id = c.id),
                    (SELECT max(cr.created_at) FROM call_results cr
                      WHERE cr.tenant_id = c.tenant_id AND cr.contact_id = c.id),
                    (SELECT max(bo.created_at) FROM booking_orders bo
                      WHERE bo.tenant_id = c.tenant_id AND bo.contact_id = c.id),
                    (SELECT max(COALESCE(p.paid_at, p.created_at)) FROM purchases p
                      WHERE p.tenant_id = c.tenant_id AND p.contact_id = c.id
                        AND lower(p.status) = 'paid')
                ) AS last_touch,
                (EXISTS (SELECT 1 FROM purchases p
                          WHERE p.tenant_id = c.tenant_id AND p.contact_id = c.id
                            AND lower(p.status) = 'paid')
                 OR EXISTS (SELECT 1 FROM opportunities w
                             WHERE w.tenant_id = c.tenant_id AND w.contact_id = c.id
                               AND w.is_won)) AS bought
         FROM contacts c
         WHERE c.tenant_id = $1",
    )
    .bind(tenant)
    .fetch_all(db)
    .await?;
    Ok(rows)
}

/// Addresses this account has told us not to mail (any class the notification gate blocks).
async fn load_suppressed(db: &PgPool, tenant: Uuid) -> Result<HashSet<String>, AppError> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT address FROM email_suppressions
          WHERE tenant_id = $1 AND mail_class IN ('all', 'notification')",
    )
    .bind(tenant)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    Ok(rows.into_iter().map(|a| a.trim().to_lowercase()).collect())
}

/// Unpaid invoices: past the due date and money still owed. `false` when this build has no
/// `invoices` table (Card 6 has not shipped) — then the group is empty and says so.
async fn invoice_candidates(
    db: &PgPool,
    tenant: Uuid,
    today: NaiveDate,
) -> Result<(bool, Vec<Candidate>), AppError> {
    let Some(cols) = table_columns(db, "invoices").await else {
        return Ok((false, Vec::new()));
    };
    let has = |n: &str| cols.iter().any(|c| c == n);
    if !(has("tenant_id") && has("contact_id") && has("status")) {
        return Ok((false, Vec::new()));
    }
    // ONE static statement: the whole row as JSON, so Card 6's column spelling never enters the SQL.
    let rows: Vec<Value> =
        sqlx::query_scalar("SELECT to_jsonb(i) FROM invoices i WHERE i.tenant_id = $1")
            .bind(tenant)
            .fetch_all(db)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "the invoices table could not be read for the report");
                Vec::new()
            });
    let mut out = Vec::new();
    for r in rows {
        let status = jtext(&r, &["status"]).unwrap_or_default().to_lowercase();
        if matches!(
            status.as_str(),
            "draft" | "paid" | "void" | "refunded" | "cancelled" | "canceled"
        ) {
            continue;
        }
        let Some(contact) = juuid(&r, &["contact_id"]) else {
            continue;
        };
        let Some(due) = jdate(&r, &["due_date", "due_on", "due_at", "due"]) else {
            continue;
        };
        if due >= today {
            continue;
        }
        let Some(owed) = outstanding_cents(&r) else {
            continue;
        };
        if owed <= 0 {
            continue;
        }
        let currency = jtext(&r, &["currency"]).unwrap_or_else(|| "USD".to_string());
        let reference = jtext(
            &r,
            &["invoice_number", "number", "reference", "ref", "name"],
        );
        let days = (today - due).num_days();
        let label = match &reference {
            Some(n) => format!("Invoice {n}"),
            None => "An invoice".to_string(),
        };
        let detail = format!(
            "{label} was due on {} ({}) — {} still owed",
            day_label(due),
            ago(days),
            money_label(owed, &currency)
        );
        out.push(Candidate {
            contact_id: contact,
            amount_cents: Some(owed),
            currency,
            detail,
            reference,
            since: Some(due),
            days,
            expired: false,
            last_touch: None,
        });
    }
    Ok((true, out))
}

/// Open quotes: sent and not accepted, or expired in the last 90 days. `false` when this build has
/// no `quotes` table (Card 4 has not shipped).
async fn quote_candidates(
    db: &PgPool,
    tenant: Uuid,
    today: NaiveDate,
) -> Result<(bool, Vec<Candidate>), AppError> {
    let Some(cols) = table_columns(db, "quotes").await else {
        return Ok((false, Vec::new()));
    };
    let has = |n: &str| cols.iter().any(|c| c == n);
    if !(has("tenant_id") && has("contact_id") && has("status")) {
        return Ok((false, Vec::new()));
    }
    let rows: Vec<Value> =
        sqlx::query_scalar("SELECT to_jsonb(q) FROM quotes q WHERE q.tenant_id = $1")
            .bind(tenant)
            .fetch_all(db)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "the quotes table could not be read for the report");
                Vec::new()
            });
    let window = today - chrono::Duration::days(QUOTE_WINDOW_DAYS);
    let mut out = Vec::new();
    for r in rows {
        let status = jtext(&r, &["status"]).unwrap_or_default().to_lowercase();
        let expired = status == "expired";
        if !(matches!(status.as_str(), "sent" | "viewed" | "pending") || expired) {
            continue;
        }
        let Some(contact) = juuid(&r, &["contact_id"]) else {
            continue;
        };
        let anchor = if expired {
            jdate(
                &r,
                &[
                    "expired_at",
                    "expires_at",
                    "expiry_date",
                    "valid_until",
                    "updated_at",
                    "created_at",
                ],
            )
        } else {
            jdate(&r, &["sent_at", "issued_at", "created_at", "updated_at"])
        };
        // A quote with no readable date cannot be shown to be old, so it stays on the list.
        if let Some(d) = anchor {
            if d < window {
                continue;
            }
        }
        let Some(total) = total_cents(&r) else {
            continue;
        };
        if total <= 0 {
            continue;
        }
        let currency = jtext(&r, &["currency"]).unwrap_or_else(|| "USD".to_string());
        let reference = jtext(
            &r,
            &[
                "quote_number",
                "number",
                "reference",
                "ref",
                "name",
                "title",
            ],
        );
        let days = anchor.map(|d| (today - d).num_days().max(0)).unwrap_or(0);
        let label = match &reference {
            Some(n) => format!("Quote {n}"),
            None => "A quote".to_string(),
        };
        let detail = if expired {
            format!(
                "{label} expired on {} ({}) — {}",
                anchor
                    .map(day_label)
                    .unwrap_or_else(|| "an unknown date".to_string()),
                ago(days),
                money_label(total, &currency)
            )
        } else {
            format!(
                "{label} was sent {} and has not been accepted — {}",
                ago(days),
                money_label(total, &currency)
            )
        };
        out.push(Candidate {
            contact_id: contact,
            amount_cents: Some(total),
            currency,
            detail,
            reference,
            since: anchor,
            days,
            expired,
            last_touch: None,
        });
    }
    Ok((true, out))
}

/// Stalled deals: an OPEN opportunity whose person has had no activity for 30 days. The deal's own
/// clock (`last_activity_at`), its notes and the person's own touches all count — a call logged on
/// the contact yesterday means the deal is not stalled.
async fn deal_candidates(
    db: &PgPool,
    tenant: Uuid,
    by_id: &HashMap<Uuid, &ContactTouch>,
    now: DateTime<Utc>,
) -> Result<(Vec<Candidate>, i64), AppError> {
    let deals = sqlx::query_as::<_, OpenDealRow>(
        "SELECT o.contact_id,
                o.name,
                COALESCE(o.value, 0)::float8 AS value,
                COALESCE(o.currency, 'USD') AS currency,
                o.last_activity_at,
                (SELECT max(da.created_at) FROM deal_activities da
                  WHERE da.opportunity_id = o.id AND da.tenant_id = o.tenant_id) AS note_at,
                ps.name AS stage_name
         FROM opportunities o
         JOIN pipeline_stages ps ON ps.id = o.stage_id
         WHERE o.tenant_id = $1 AND NOT o.is_won AND NOT o.is_lost",
    )
    .bind(tenant)
    .fetch_all(db)
    .await?;

    let cutoff = now - chrono::Duration::days(STALLED_DAYS);
    let mut out = Vec::new();
    let mut without_contact = 0i64;
    for d in deals {
        let Some(cid) = d.contact_id else {
            without_contact += 1;
            continue;
        };
        let contact_touch = by_id.get(&cid).and_then(|c| c.last_touch);
        let last = [Some(d.last_activity_at), d.note_at, contact_touch]
            .into_iter()
            .flatten()
            .max();
        let Some(last) = last else {
            continue;
        };
        if last >= cutoff {
            continue;
        }
        let days = (now - last).num_days().max(0);
        let cents = (d.value * 100.0).round() as i64;
        let detail = format!(
            "Deal “{}” is open in {} — no activity for {} — deal value {}",
            d.name,
            d.stage_name,
            days_word(days),
            money_label(cents, &d.currency)
        );
        out.push(Candidate {
            contact_id: cid,
            amount_cents: Some(cents),
            currency: d.currency.clone(),
            detail,
            reference: Some(d.name.clone()),
            since: Some(last.date_naive()),
            days,
            expired: false,
            last_touch: Some(last),
        });
    }
    Ok((out, without_contact))
}

/// Quiet leads: no activity for 60 days and never bought. The clock starts at the contact's
/// creation when there has never been a touch at all.
fn quiet_candidates(contacts: &[ContactTouch], now: DateTime<Utc>) -> Vec<Candidate> {
    let cutoff = now - chrono::Duration::days(QUIET_DAYS);
    contacts
        .iter()
        .filter(|c| c.is_active && !c.bought)
        .filter_map(|c| {
            let anchor = c.last_touch.unwrap_or(c.created_at);
            if anchor >= cutoff {
                return None;
            }
            let days = (now - anchor).num_days().max(0);
            let detail = format!(
                "No activity since {} ({}) — never bought",
                day_label(anchor.date_naive()),
                ago(days)
            );
            Some(Candidate {
                contact_id: c.id,
                amount_cents: None,
                currency: String::new(),
                detail,
                reference: None,
                since: Some(anchor.date_naive()),
                days,
                expired: false,
                last_touch: Some(anchor),
            })
        })
        .collect()
}

/// Won and lost deals closed in the last 12 months, per currency. The close date is the last move
/// into a won or lost stage (the stage history), falling back to the stage clock and then the row's
/// own timestamp — a deal won two years ago and renamed yesterday must not count as won this year.
async fn closed_rows(db: &PgPool, tenant: Uuid) -> Result<Vec<ClosedRow>, AppError> {
    let rows = sqlx::query_as::<_, ClosedRow>(
        "SELECT COALESCE(o.currency, 'USD') AS currency,
                count(*) FILTER (WHERE o.is_won) AS won,
                count(*) FILTER (WHERE o.is_lost) AS lost,
                COALESCE(sum(o.value) FILTER (WHERE o.is_won), 0)::float8 AS won_value
         FROM opportunities o
         WHERE o.tenant_id = $1
           AND (o.is_won OR o.is_lost)
           AND COALESCE(
                 (SELECT max(h.moved_at)
                    FROM opportunity_stage_history h
                    JOIN pipeline_stages hs ON hs.id = h.to_stage_id
                   WHERE h.opportunity_id = o.id AND h.tenant_id = o.tenant_id
                     AND (hs.is_won OR hs.is_lost)),
                 o.stage_entered_at,
                 o.updated_at) >= now() - interval '12 months'
         GROUP BY 1",
    )
    .bind(tenant)
    .fetch_all(db)
    .await?;
    Ok(rows)
}

// ── the rules (pure, unit-tested) ───────────────────────────────────────────────────────────

/// First fit wins: for each group in order, keep the rows whose person no group above claimed.
/// Returns the rows kept per group and how many rows each group lost to a group above it.
fn assign_groups(sets: Vec<Vec<Candidate>>) -> (Vec<Vec<Candidate>>, Vec<i64>) {
    let mut seen: HashSet<Uuid> = HashSet::new();
    let mut kept: Vec<Vec<Candidate>> = Vec::new();
    let mut dropped: Vec<i64> = Vec::new();
    for rows in sets {
        let mut keep = Vec::new();
        let mut lost = 0i64;
        for c in rows {
            if seen.insert(c.contact_id) {
                keep.push(c);
            } else {
                lost += 1;
            }
        }
        kept.push(keep);
        dropped.push(lost);
    }
    (kept, dropped)
}

/// The quiet-lead estimate, or the honest reason there is none. `rows` is the account's closed
/// deals from the last 12 months, per currency.
fn estimate(quiet_leads: i64, rows: &[ClosedRow]) -> Estimate {
    let won: i64 = rows.iter().map(|r| r.won).sum();
    let closed: i64 = rows.iter().map(|r| r.won + r.lost).sum();
    let leads = format!(
        "{quiet_leads} quiet lead{}",
        if quiet_leads == 1 { "" } else { "s" }
    );

    if won < ESTIMATE_MIN_WON || closed < ESTIMATE_MIN_CLOSED {
        return Estimate {
            eligible: false,
            won,
            closed,
            avg_won_cents: None,
            win_rate: None,
            currency: None,
            amount_cents: None,
            sentence: format!(
                "Last 12 months: {won} won and {closed} closed deal(s) — the estimate needs at least \
                 {ESTIMATE_MIN_WON} won and {ESTIMATE_MIN_CLOSED} closed, so {leads} are counted and \
                 no dollar value is shown."
            ),
        };
    }

    let with_closed: Vec<&ClosedRow> = rows.iter().filter(|r| r.won + r.lost > 0).collect();
    if with_closed.len() != 1 {
        let list = with_closed
            .iter()
            .map(|r| r.currency.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        return Estimate {
            eligible: false,
            won,
            closed,
            avg_won_cents: None,
            win_rate: None,
            currency: None,
            amount_cents: None,
            sentence: format!(
                "This account's closed deals from the last 12 months are in more than one currency \
                 ({list}), so one average would be made up — {leads} are counted and no dollar \
                 value is shown."
            ),
        };
    }

    let r = with_closed[0];
    let total_closed = r.won + r.lost;
    let avg_won_cents = ((r.won_value / r.won as f64) * 100.0).round() as i64;
    let win_rate = r.won as f64 / total_closed as f64;
    let amount_cents =
        (quiet_leads as f64 * r.won_value / total_closed as f64 * 100.0).round() as i64;
    let sentence = format!(
        "Estimate: {leads} × average won deal {} × win rate {:.1}% = {} — from this account's last \
         12 months ({} won, {} closed).",
        money_label(avg_won_cents, &r.currency),
        win_rate * 100.0,
        money_label(amount_cents, &r.currency),
        r.won,
        total_closed
    );
    Estimate {
        eligible: true,
        won,
        closed,
        avg_won_cents: Some(avg_won_cents),
        win_rate: Some(win_rate),
        currency: Some(r.currency.clone()),
        amount_cents: Some(amount_cents),
        sentence,
    }
}

/// What an invoice still owes: an explicit balance when the row carries one, otherwise the total
/// minus what has been paid.
fn outstanding_cents(v: &Value) -> Option<i64> {
    if let Some(c) = [
        "balance_cents",
        "amount_due_cents",
        "outstanding_cents",
        "balance_due_cents",
        "amount_remaining_cents",
    ]
    .iter()
    .find_map(|k| v.get(*k).and_then(json_number_as_cents))
    {
        return Some(c);
    }
    if let Some(c) = [
        "balance",
        "amount_due",
        "outstanding",
        "balance_due",
        "amount_remaining",
    ]
    .iter()
    .find_map(|k| v.get(*k).and_then(json_dollars_as_cents))
    {
        return Some(c);
    }
    let total = total_cents(v)?;
    let paid = paid_cents(v).unwrap_or(0);
    Some((total - paid).max(0))
}

/// The invoice or quote total, in cents.
fn total_cents(v: &Value) -> Option<i64> {
    if let Some(c) = [
        "total_cents",
        "grand_total_cents",
        "total_amount_cents",
        "amount_cents",
    ]
    .iter()
    .find_map(|k| v.get(*k).and_then(json_number_as_cents))
    {
        return Some(c);
    }
    ["total", "grand_total", "total_amount", "amount"]
        .iter()
        .find_map(|k| v.get(*k).and_then(json_dollars_as_cents))
}

/// What has already been paid on an invoice, in cents.
fn paid_cents(v: &Value) -> Option<i64> {
    if let Some(c) = ["amount_paid_cents", "paid_cents", "amount_paid"]
        .iter()
        .find_map(|k| v.get(*k).and_then(json_number_as_cents))
    {
        return Some(c);
    }
    ["amount_paid_dollars", "paid"]
        .iter()
        .find_map(|k| v.get(*k).and_then(json_dollars_as_cents))
}

// ── small JSON readers (a card's own column spelling never enters the SQL) ────────────────────

fn jtext(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| v.get(*k).and_then(Value::as_str))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn juuid(v: &Value, keys: &[&str]) -> Option<Uuid> {
    keys.iter()
        .find_map(|k| v.get(*k).and_then(Value::as_str))
        .and_then(|s| Uuid::parse_str(s.trim()).ok())
}

fn jdate(v: &Value, keys: &[&str]) -> Option<NaiveDate> {
    keys.iter()
        .find_map(|k| v.get(*k).and_then(Value::as_str))
        .and_then(|s| {
            let head: String = s.trim().chars().take(10).collect();
            NaiveDate::parse_from_str(&head, "%Y-%m-%d").ok()
        })
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn day_label(d: NaiveDate) -> String {
    let m = MONTHS[(d.month() - 1) as usize];
    format!("{m} {}, {}", d.day(), d.year())
}

/// "1 day" / "12 days" — for a sentence that already says "for": "no activity for 12 days".
fn days_word(days: i64) -> String {
    match days {
        d if d <= 0 => "less than a day".to_string(),
        1 => "1 day".to_string(),
        d => format!("{d} days"),
    }
}

fn ago(days: i64) -> String {
    match days {
        d if d <= 0 => "today".to_string(),
        1 => "1 day ago".to_string(),
        d => format!("{d} days ago"),
    }
}

/// Rows of one group: the biggest amount first; a group with no amounts (quiet leads) oldest
/// touch first — the longest-neglected person is at the top.
fn sort_rows(rows: &mut [Candidate], by_id: &HashMap<Uuid, &ContactTouch>) {
    let name_of = |c: &Candidate| -> String {
        by_id
            .get(&c.contact_id)
            .and_then(|ct| ct.name.clone())
            .unwrap_or_default()
            .to_lowercase()
    };
    let money = rows.iter().any(|c| c.amount_cents.is_some());
    rows.sort_by(|a, b| {
        if money {
            b.amount_cents
                .unwrap_or(0)
                .cmp(&a.amount_cents.unwrap_or(0))
                .then_with(|| name_of(a).cmp(&name_of(b)))
        } else {
            a.last_touch
                .cmp(&b.last_touch)
                .then_with(|| name_of(a).cmp(&name_of(b)))
        }
    });
}

/// A group's total, NEVER added across currencies: one currency gives a single total, more than
/// one gives a list (and no single figure).
fn group_totals(rows: &[Candidate]) -> (Option<i64>, Option<String>, Vec<Value>) {
    let mut by_currency: BTreeMap<String, i64> = BTreeMap::new();
    for c in rows {
        if let Some(a) = c.amount_cents {
            let cur = if c.currency.trim().is_empty() {
                "USD".to_string()
            } else {
                c.currency.clone()
            };
            *by_currency.entry(cur).or_insert(0) += a;
        }
    }
    let totals: Vec<Value> = by_currency
        .iter()
        .map(|(cur, cents)| {
            json!({
                "currency": cur,
                "total_cents": cents,
                "total_label": money_label(*cents, cur),
            })
        })
        .collect();
    if by_currency.len() == 1 {
        let (cur, cents) = by_currency
            .iter()
            .next()
            .map(|(c, v)| (c.clone(), *v))
            .unwrap_or_else(|| ("USD".to_string(), 0));
        (Some(cents), Some(cur), totals)
    } else {
        (None, None, totals)
    }
}

fn row_json(c: &Candidate, contact: Option<&ContactTouch>, suppressed: &HashSet<String>) -> Value {
    let name = contact
        .and_then(|ct| ct.name.clone())
        .unwrap_or_else(|| "Unnamed contact".to_string());
    let email = contact.and_then(|ct| ct.email.clone());
    let usable = email
        .as_deref()
        .map(|e| e.trim().contains('@'))
        .unwrap_or(false);
    let blocked = email
        .as_deref()
        .map(|e| suppressed.contains(&e.trim().to_lowercase()))
        .unwrap_or(false);
    json!({
        "contact_id": c.contact_id,
        "name": name,
        "email": email,
        "phone": contact.and_then(|ct| ct.phone.clone()),
        "amount_cents": c.amount_cents,
        "currency": if c.currency.is_empty() { Value::Null } else { json!(c.currency) },
        "amount_label": c.amount_cents.map(|a| money_label(a, if c.currency.is_empty() { "USD" } else { &c.currency })),
        "detail": c.detail,
        "reference": c.reference,
        "since": c.since.map(|d| d.format("%Y-%m-%d").to_string()),
        "days": c.days,
        "expired": c.expired,
        "last_activity_at": c.last_touch.map(|t| t.to_rfc3339()),
        "do_not_contact": blocked,
        "can_email": usable && !blocked,
    })
}

// ── "Create follow-up" ──────────────────────────────────────────────────────────────────────

#[derive(Debug, sqlx::FromRow)]
struct ContactLite {
    first_name: String,
    last_name: String,
    email: Option<String>,
}

/// `POST /api/money-left/follow-up` — writes ONE draft message into the Approvals queue for that
/// person. Nothing is sent here: the draft is an `agent_drafts` row and the queue's own Approve is
/// the one send door. A second press hands back the SAME draft (one result per person per group).
pub async fn create_follow_up(
    state: &AppState,
    tenant: Uuid,
    contact_id: Uuid,
    group_raw: &str,
    actor: Option<Uuid>,
) -> Result<Value, AppError> {
    let db = &state.db;
    let group = GROUPS
        .iter()
        .find(|g| g.key == group_raw.trim())
        .ok_or_else(|| {
            AppError::Validation(format!(
                "'{}' is not a group on this report — use one of: {}.",
                group_raw.trim(),
                GROUPS.iter().map(|g| g.key).collect::<Vec<_>>().join(", ")
            ))
        })?;

    let contact = sqlx::query_as::<_, ContactLite>(
        "SELECT first_name, last_name, email FROM contacts
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tenant)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Contact {contact_id} not found")))?;
    let full_name = format!("{} {}", contact.first_name.trim(), contact.last_name.trim())
        .trim()
        .to_string();

    // The person must be on the list RIGHT NOW, in that group: a stale screen cannot draft for
    // somebody who has since paid, replied or bought.
    let rep = report(state, tenant).await?;
    let mut hit: Option<Value> = None;
    let mut elsewhere: Option<String> = None;
    for g in rep["groups"].as_array().cloned().unwrap_or_default() {
        let key = g["key"].as_str().unwrap_or("").to_string();
        let label = g["label"].as_str().unwrap_or("").to_string();
        let in_group = g["rows"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .find(|r| r["contact_id"].as_str() == Some(contact_id.to_string().as_str()))
                    .cloned()
            })
            .unwrap_or(None);
        if let Some(row) = in_group {
            if key == group.key {
                hit = Some(row);
            } else {
                elsewhere = Some(label);
            }
            break;
        }
    }
    let Some(row) = hit else {
        return Err(AppError::Validation(match elsewhere {
            Some(label) => format!(
                "{full_name} is now under “{label}” on this report — open the report again and \
                 press Create follow-up there. No draft was made."
            ),
            None => format!(
                "{full_name} is not on the list any more — something changed on their record, so \
                 no draft was made. Open the report again for the current list."
            ),
        }));
    };

    let email = contact
        .email
        .as_deref()
        .map(str::trim)
        .filter(|e| e.contains('@'))
        .map(str::to_string);
    let Some(email) = email else {
        return Err(AppError::Validation(format!(
            "{full_name} has no email address, so no message draft was made — call them instead."
        )));
    };
    if let Some(reason) = crate::mail_compliance::suppression(
        db,
        tenant,
        &email,
        crate::mail_compliance::CLASS_NOTIFICATION,
    )
    .await
    {
        return Err(AppError::Validation(format!(
            "{full_name} asked not to be contacted ({reason}), so no draft was made."
        )));
    }

    // The same operator agent and caps the contact's Next step box uses.
    crate::next_step::service::ensure_agent_row(db, tenant).await?;
    let def = crate::agent_drafts::agent_def(db, tenant, AGENT_SLUG).await?;
    crate::agent_drafts::enforce_caps(db, tenant, &def).await?;

    let (title, subject, body) = follow_up_copy(group.key, &row, &full_name, &contact.first_name);
    let key = format!("{contact_id}:{}", group.key);
    let meta = json!({
        "source": "money_left",
        "group": group.key,
        "money_left_key": key,
        "amount_cents": row["amount_cents"],
        "currency": row["currency"],
        "detail": row["detail"],
        "report_as_of": rep["as_of"],
        "by": actor,
    });
    let audience = json!({ "contact_id": contact_id });

    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO agent_drafts
            (tenant_id, agent, channel, title, subject, body, audience, meta)
         VALUES ($1, $2, 'email', $3, $4, $5, $6, $7)
         ON CONFLICT (tenant_id, (meta->>'money_left_key'))
           WHERE (meta->>'source') = 'money_left' AND status = 'draft'
           DO NOTHING
         RETURNING id",
    )
    .bind(tenant)
    .bind(AGENT_SLUG)
    .bind(&title)
    .bind(&subject)
    .bind(&body)
    .bind(&audience)
    .bind(&meta)
    .fetch_optional(db)
    .await?;

    let (draft_id, created) = match inserted {
        Some(id) => (id, true),
        None => {
            let existing: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM agent_drafts
                  WHERE tenant_id = $1 AND meta->>'source' = 'money_left'
                    AND meta->>'money_left_key' = $2 AND status = 'draft'
                  ORDER BY created_at LIMIT 1",
            )
            .bind(tenant)
            .bind(&key)
            .fetch_optional(db)
            .await?;
            match existing {
                Some(id) => (id, false),
                None => {
                    return Err(AppError::Conflict(format!(
                        "A draft like this was just handled — approve or decline the one in the \
                         Approvals queue, then press Create follow-up again. Nothing new was made."
                    )))
                }
            }
        }
    };

    let draft = sqlx::query_scalar::<_, Value>(
        "SELECT to_jsonb(d) - 'tenant_id' FROM agent_drafts d WHERE d.id = $1 AND d.tenant_id = $2",
    )
    .bind(draft_id)
    .bind(tenant)
    .fetch_optional(db)
    .await?
    .unwrap_or_else(|| json!({ "id": draft_id }));

    Ok(json!({
        "created": created,
        "draft": draft,
        "sentence": if created {
            "Draft ready in your Approvals queue — nothing is sent until you press Approve there."
        } else {
            "You already have this draft in your Approvals queue — no second draft was made."
        },
    }))
}

/// The drafted message: ONE short plain-English follow-up that quotes only what the record holds
/// (the amount, the date, the days) and leaves the sender's name and phone as [placeholders].
fn follow_up_copy(
    group: &str,
    row: &Value,
    full_name: &str,
    first_name: &str,
) -> (String, String, String) {
    let first = first_name.trim();
    let hi = if first.is_empty() {
        "Hi,".to_string()
    } else {
        format!("Hi {first},")
    };
    let sign = "[Your name]\n[Your phone]";
    let amount_cents = row["amount_cents"].as_i64();
    let currency = row["currency"].as_str().unwrap_or("USD");
    let money = amount_cents
        .map(|c| money_label(c, currency))
        .unwrap_or_default();
    let reference = row["reference"].as_str().unwrap_or("").trim().to_string();
    let since = row["since"]
        .as_str()
        .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
    let days = row["days"].as_i64().unwrap_or(0).max(0);
    let expired = row["expired"].as_bool().unwrap_or(false);

    match group {
        "unpaid_invoices" => {
            let what = if reference.is_empty() {
                "your invoice".to_string()
            } else {
                format!("invoice {reference}")
            };
            let subject = if reference.is_empty() {
                format!("Invoice reminder — {money} still owed")
            } else {
                format!("Invoice {reference} — {money} still owed")
            };
            let body =
                format!(
                "{hi}\n\nA friendly reminder that {what} for {money} was due on {} and is still \
                 open. If it has already been paid, thank you — please ignore this note.\n\nCould \
                 you let me know when we can expect the payment?\n\n{sign}",
                since.map(day_label).unwrap_or_else(|| "the due date".to_string())
            );
            let title = format!("Follow-up — {full_name} — unpaid {what} ({money})");
            (title, subject, body)
        }
        "open_quotes" => {
            if expired {
                let subject = format!("Your quote for {money} has expired");
                let body =
                    format!(
                    "{hi}\n\nThe quote we sent you for {money} expired on {}. I am happy to send \
                     an updated one with today's prices — would you like me to?\n\n{sign}",
                    since.map(day_label).unwrap_or_else(|| "its expiry date".to_string())
                );
                let title = format!("Follow-up — {full_name} — expired quote ({money})");
                (title, subject, body)
            } else {
                let subject = format!("Following up on your quote for {money}");
                let body = format!(
                    "{hi}\n\nI wanted to follow up on the quote we sent you for {money} ({}). It \
                     is still open, and I would be glad to answer any questions or change anything \
                     in it.\n\nWould you like to go ahead, or is there something you would like \
                     adjusted?\n\n{sign}",
                    ago(days)
                );
                let title = format!("Follow-up — {full_name} — open quote ({money})");
                (title, subject, body)
            }
        }
        "stalled_deals" => {
            let deal = if reference.is_empty() {
                "the deal we discussed".to_string()
            } else {
                format!("“{reference}”")
            };
            let subject = if reference.is_empty() {
                "Checking in".to_string()
            } else {
                format!("Checking in on {reference}")
            };
            let body = format!(
                "{hi}\n\nI am checking in on {deal}. It has been {days} days since the last \
                 activity on it, and I wanted to see where things stand.\n\nIs this still \
                 something you would like to move forward with? I am happy to pick it up from \
                 wherever it stopped.\n\n{sign}"
            );
            let title = format!("Follow-up — {full_name} — stalled deal {deal}");
            (title, subject, body)
        }
        _ => {
            let subject = "Checking in".to_string();
            let body = format!(
                "{hi}\n\nIt has been a while since we last spoke, and I wanted to check in to see \
                 how you are doing and whether there is anything I can help with.\n\n{sign}"
            );
            let title = format!("Follow-up — {full_name} — quiet lead");
            (title, subject, body)
        }
    }
}

// ── tests ───────────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(contact: u128, amount: Option<i64>) -> Candidate {
        Candidate {
            contact_id: Uuid::from_u128(contact),
            amount_cents: amount,
            currency: "USD".to_string(),
            detail: String::new(),
            reference: None,
            since: None,
            days: 0,
            expired: false,
            last_touch: None,
        }
    }

    #[test]
    fn one_person_one_group_and_the_first_group_wins() {
        // The same person holds an unpaid invoice, an open quote, a stalled deal and a quiet lead.
        let sets = vec![
            vec![cand(1, Some(10_000))],
            vec![cand(1, Some(50_000)), cand(2, Some(20_000))],
            vec![
                cand(1, Some(70_000)),
                cand(2, Some(30_000)),
                cand(3, Some(5_000)),
            ],
            vec![cand(1, None), cand(3, None), cand(4, None)],
        ];
        let (kept, dropped) = assign_groups(sets);
        // person 1 is listed under unpaid invoices ONLY
        assert_eq!(kept[0].len(), 1);
        assert_eq!(kept[0][0].contact_id, Uuid::from_u128(1));
        assert!(kept[1].iter().all(|c| c.contact_id != Uuid::from_u128(1)));
        assert_eq!(kept[1].len(), 1); // person 2's quote
        assert_eq!(kept[2].len(), 1); // person 3's stalled deal (1 and 2 are claimed above)
        assert_eq!(kept[2][0].contact_id, Uuid::from_u128(3));
        assert_eq!(kept[3].len(), 1); // person 4 only
        assert_eq!(kept[3][0].contact_id, Uuid::from_u128(4));
        assert_eq!(dropped, vec![0, 1, 2, 2]);
    }

    #[test]
    fn a_new_account_shows_no_invented_dollar_value() {
        // 9 won of 29 closed: one short on both arms — count only, no dollar value.
        let rows = vec![ClosedRow {
            currency: "USD".to_string(),
            won: 9,
            lost: 20,
            won_value: 90_000.0,
        }];
        let e = estimate(4, &rows);
        assert!(!e.eligible);
        assert_eq!(e.amount_cents, None);
        assert_eq!(e.avg_won_cents, None);
        assert_eq!(e.win_rate, None);
        assert!(e.sentence.contains("9 won and 29 closed"));
        assert!(e.sentence.contains("4 quiet leads"));
        assert!(!e.sentence.contains('$'));
        // No deals at all (a brand-new account).
        let e2 = estimate(0, &[]);
        assert!(!e2.eligible);
        assert_eq!(e2.amount_cents, None);
        assert!(e2.sentence.contains("0 won and 0 closed"));
    }

    #[test]
    fn estimate_needs_both_arms_and_the_math_is_people_times_avg_times_win_rate() {
        // 10 won of 30 closed: exactly the line — eligible.
        let rows = vec![ClosedRow {
            currency: "USD".to_string(),
            won: 10,
            lost: 20,
            won_value: 100_000.0, // $100,000 over 10 won = $10,000 average
        }];
        let e = estimate(6, &rows);
        assert!(e.eligible);
        assert_eq!(e.avg_won_cents, Some(1_000_000));
        assert!((e.win_rate.unwrap() - 1.0 / 3.0).abs() < 1e-9);
        // 6 x $10,000 x 1/3 = $20,000
        assert_eq!(e.amount_cents, Some(2_000_000));
        assert!(e.sentence.starts_with("Estimate:"));
        assert!(e.sentence.contains("$20,000.00"));

        // 12 won of 25 closed: enough won, not enough closed → still no dollar value.
        let rows = vec![ClosedRow {
            currency: "USD".to_string(),
            won: 12,
            lost: 13,
            won_value: 120_000.0,
        }];
        let e = estimate(3, &rows);
        assert!(!e.eligible);
        assert_eq!(e.amount_cents, None);

        // Two currencies: never averaged together.
        let rows = vec![
            ClosedRow {
                currency: "USD".to_string(),
                won: 12,
                lost: 20,
                won_value: 120_000.0,
            },
            ClosedRow {
                currency: "EUR".to_string(),
                won: 4,
                lost: 4,
                won_value: 40_000.0,
            },
        ];
        let e = estimate(3, &rows);
        assert!(!e.eligible);
        assert_eq!(e.amount_cents, None);
        assert!(e.sentence.contains("more than one currency"));
    }

    #[test]
    fn an_invoice_still_owes_balance_or_total_minus_paid() {
        let with_balance =
            json!({"balance_cents": 42_000, "total_cents": 100_000, "amount_paid_cents": 58_000});
        assert_eq!(outstanding_cents(&with_balance), Some(42_000));
        let dollars_balance = json!({"balance": 12.5});
        assert_eq!(outstanding_cents(&dollars_balance), Some(1_250));
        let total_minus_paid = json!({"total_cents": 100_000, "amount_paid_cents": 40_000});
        assert_eq!(outstanding_cents(&total_minus_paid), Some(60_000));
        let dollars_total = json!({"total": 500.0});
        assert_eq!(outstanding_cents(&dollars_total), Some(50_000));
        // paid in full is not owed
        let paid = json!({"total_cents": 50_000, "amount_paid_cents": 50_000});
        assert_eq!(outstanding_cents(&paid), Some(0));
        // nothing readable: skip rather than invent
        assert_eq!(outstanding_cents(&json!({"status": "sent"})), None);
    }

    #[test]
    fn group_totals_are_per_currency_and_sums_match_rows() {
        let mut a = cand(1, Some(10_000));
        a.currency = "USD".to_string();
        let mut b = cand(2, Some(5_500));
        b.currency = "USD".to_string();
        let (total, currency, totals) = group_totals(&[a.clone(), b.clone()]);
        assert_eq!(total, Some(15_500));
        assert_eq!(currency.as_deref(), Some("USD"));
        assert_eq!(totals.len(), 1);

        let mut c = cand(3, Some(2_000));
        c.currency = "EUR".to_string();
        let (total, currency, totals) = group_totals(&[a, b, c]);
        assert_eq!(
            total, None,
            "two currencies must not be added into one figure"
        );
        assert_eq!(currency, None);
        assert_eq!(totals.len(), 2);

        // quiet leads carry no amount at all
        let (total, currency, totals) = group_totals(&[cand(9, None)]);
        assert_eq!(total, None);
        assert_eq!(currency, None);
        assert!(totals.is_empty());
    }

    #[test]
    fn the_follow_up_copy_quotes_only_the_records_own_numbers() {
        let row = json!({
            "amount_cents": 125_000,
            "currency": "USD",
            "reference": "INV-0042",
            "since": "2026-12-01",
            "days": 27,
            "expired": false,
        });
        let (title, subject, body) = follow_up_copy("unpaid_invoices", &row, "Jane Doe", "Jane");
        assert!(subject.contains("$1,250.00"));
        assert!(body.contains("$1,250.00"));
        assert!(body.contains("December 1, 2026"));
        assert!(body.contains("Hi Jane,"));
        assert!(body.contains("[Your name]") && body.contains("[Your phone]"));
        assert!(title.contains("Jane Doe") && title.contains("INV-0042"));
        assert!(!body.contains("50%") && !body.contains("discount"));

        let quote = json!({"amount_cents": 50_000, "currency": "USD", "days": 9, "expired": false});
        let (_, subject, body) = follow_up_copy("open_quotes", &quote, "Bob Roe", "Bob");
        assert!(subject.contains("$500.00"));
        assert!(body.contains("9 days ago"));
        assert!(body.contains("$500.00"));

        let expired = json!({"amount_cents": 50_000, "currency": "USD", "since": "2026-11-20", "days": 38, "expired": true});
        let (_, subject, body) = follow_up_copy("open_quotes", &expired, "Bob Roe", "Bob");
        assert!(subject.contains("expired"));
        assert!(body.contains("November 20, 2026"));

        let deal = json!({"reference": "Kitchen remodel", "days": 41});
        let (_, subject, body) = follow_up_copy("stalled_deals", &deal, "Ann Poe", "Ann");
        assert!(subject.contains("Kitchen remodel"));
        assert!(body.contains("41 days"));
        assert!(!body.contains('$'));

        let (_, subject, body) = follow_up_copy("quiet_leads", &json!({}), "Ann Poe", "Ann");
        assert_eq!(subject, "Checking in");
        assert!(body.contains("Hi Ann,"));
        assert!(!body.contains('$'));
    }

    #[test]
    fn the_stalled_detail_reads_for_n_days_not_n_days_ago() {
        assert_eq!(days_word(0), "less than a day");
        assert_eq!(days_word(1), "1 day");
        assert_eq!(days_word(40), "40 days");
        assert_eq!(ago(40), "40 days ago");
    }

    #[test]
    fn a_contact_with_no_first_name_still_gets_a_polite_draft() {
        let row = json!({"amount_cents": 500, "currency": "USD", "days": 2});
        let (_, _, body) = follow_up_copy("quiet_leads", &row, "  ", "");
        assert!(body.starts_with("Hi,"));
        assert!(!body.contains("Hi ,"));
    }
}
