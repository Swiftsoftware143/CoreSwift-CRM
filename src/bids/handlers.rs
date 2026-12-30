//! HTTP arms for the government bid tracker: the console / issued-key surface. Every arm is scoped
//! to the workspace on the credential; the body never chooses the tenant.

use axum::{
    extract::{Path, Query, State},
    Extension, Json,
};
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};
use std::collections::HashMap;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};

use super::service::{self, Bid, BidInput, BidSettings};

type Result<T> = std::result::Result<T, AppError>;

fn tenant_of(c: &Claims) -> Result<Uuid> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

/// `Option<Option<T>>` from JSON: absent = `None` (leave it), `null` = `Some(None)` (clear it),
/// a value = `Some(Some(v))`. This is what lets one PATCH both move a deadline and clear it.
fn double_option<'de, D>(d: D) -> std::result::Result<Option<Option<String>>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<String>::deserialize(d).map(Some)
}

/// The create / update body. Every field is optional: an update changes what it is given.
#[derive(Debug, Deserialize)]
pub struct BidBody {
    pub title: Option<String>,
    pub agency: Option<String>,
    pub solicitation_number: Option<String>,
    pub link: Option<String>,
    pub bidding_business: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub question_deadline: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub due_at: Option<Option<String>>,
    pub deadline_tz: Option<String>,
    pub status: Option<String>,
    pub notes: Option<String>,
    pub files: Option<Value>,
    #[serde(default, deserialize_with = "double_option")]
    pub contact_id: Option<Option<String>>,
}

impl BidBody {
    /// Fold the body into the service input. `null` for a deadline or the contact means "clear it"
    /// (an empty string does the same job for a deadline).
    fn into_input(self) -> BidInput {
        let flat = |v: Option<Option<String>>| match v {
            None => None,
            Some(None) => Some(String::new()),
            Some(Some(s)) => Some(s),
        };
        BidInput {
            title: self.title,
            agency: self.agency,
            solicitation_number: self.solicitation_number,
            link: self.link,
            bidding_business: self.bidding_business,
            question_deadline: flat(self.question_deadline),
            due_at: flat(self.due_at),
            deadline_tz: self.deadline_tz,
            status: self.status,
            notes: self.notes,
            files: self.files,
            contact_id: flat(self.contact_id),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct SettingsBody {
    pub due_days_before: Option<Vec<i64>>,
    pub question_days_before: Option<Vec<i64>>,
}

/// The workspace contacts the "Contact at the agency" picker offers (id, name, email) — small,
/// the picker only needs something to choose from.
async fn contact_options(s: &crate::AppState, tenant: Uuid) -> Vec<Value> {
    let rows: Vec<(Uuid, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, NULLIF(btrim(concat_ws(' ', first_name, last_name)), ''), NULLIF(btrim(email), '') \
           FROM contacts WHERE tenant_id = $1 AND is_active IS NOT FALSE \
          ORDER BY lower(coalesce(first_name, '')), lower(coalesce(last_name, '')), id \
          LIMIT 500",
    )
    .bind(tenant)
    .fetch_all(&s.db)
    .await
    .unwrap_or_default();
    rows.into_iter()
        .filter_map(|(id, name, email)| {
            let label = match (name.as_deref(), email.as_deref()) {
                (Some(n), Some(e)) => format!("{n} <{e}>"),
                (Some(n), None) => n.to_string(),
                (None, Some(e)) => e.to_string(),
                (None, None) => return None,
            };
            let display_name = name.unwrap_or_else(|| label.clone());
            Some(json!({
                "id": id,
                "name": display_name,
                "email": email,
                "label": label,
            }))
        })
        .collect()
}

/// GET /api/bids?status=&q= — the book sorted by the next deadline, the report (including the bids
/// with no due date, which the screen warns about), the reminder days and the contact picker.
pub async fn list_bids(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let want_status = q
        .get("status")
        .cloned()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let search = q
        .get("q")
        .cloned()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let mut bids: Vec<Bid> = sqlx::query_as(concat!(
        "SELECT ",
        service::bid_cols!(),
        " FROM bids WHERE tenant_id = $1"
    ))
    .bind(tenant)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?;
    if !want_status.is_empty() && want_status != "all" {
        bids.retain(|b| b.status == want_status);
    }
    if !search.is_empty() {
        bids.retain(|b| {
            b.title.to_lowercase().contains(&search)
                || b.agency.to_lowercase().contains(&search)
                || b.solicitation_number.to_lowercase().contains(&search)
                || b.bidding_business.to_lowercase().contains(&search)
                || b.notes.to_lowercase().contains(&search)
        });
    }
    service::sort_by_next_deadline(&mut bids);
    let mut records = Vec::with_capacity(bids.len());
    for b in &bids {
        records.push(service::record_json(&s.db, b, false).await);
    }
    let report = service::report(&s.db, tenant).await;
    let settings = service::read_settings(&s.db, tenant).await;
    let contacts = contact_options(&s, tenant).await;
    Ok(Json(json!({
        "bids": records,
        "report": report,
        "settings": settings,
        "statuses": service::STATUSES.iter().map(|st| json!({
            "value": st, "label": service::status_label(st)
        })).collect::<Vec<_>>(),
        "contacts": contacts,
        "sorted_by": "next_deadline",
    })))
}

/// GET /api/bids/settings — the reminder days (David's starting values until somebody changes them).
pub async fn get_settings(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let settings = service::read_settings(&s.db, tenant).await;
    Ok(Json(json!({
        "settings": settings,
        "defaults": BidSettings::default(),
        "open_tasks": sqlx::query_scalar::<_, i64>(
            "SELECT count(*)::bigint FROM bid_tasks WHERE tenant_id = $1 AND status = 'open'"
        ).bind(tenant).fetch_one(&s.db).await.unwrap_or(0),
    })))
}

/// PUT /api/bids/settings — change the reminder days. Every open bid's tasks are re-scheduled in
/// the same request, so the task list follows the new days immediately.
pub async fn put_settings(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<SettingsBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let current = service::read_settings(&s.db, tenant).await;
    let next = service::merge_settings(
        &current,
        body.due_days_before.as_deref(),
        body.question_days_before.as_deref(),
    )?;
    service::save_settings(&s.db, tenant, &next).await?;
    let rescheduled = service::reschedule_all(&s.db, tenant).await?;
    Ok(Json(json!({
        "settings": next,
        "bids_rescheduled": rescheduled,
    })))
}

/// POST /api/bids — one bid record. Its reminder tasks exist the moment this answers.
pub async fn create_bid(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<BidBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let bid = service::create_bid(&s.db, tenant, &body.into_input()).await?;
    let record = service::record_json(&s.db, &bid, true).await;
    Ok(Json(json!({ "bid": record })))
}

/// GET /api/bids/:id — one bid with its reminder tasks (open and cleared, with the reason).
pub async fn get_bid(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let bid = service::load_bid(&s.db, tenant, id).await?;
    let record = service::record_json(&s.db, &bid, true).await;
    Ok(Json(json!({ "bid": record })))
}

/// PATCH /api/bids/:id — move a deadline (its tasks move with it), change the status (Submitted,
/// Lost and No bid clear the open tasks), edit any field.
pub async fn patch_bid(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<BidBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let bid = service::update_bid(&s.db, tenant, id, &body.into_input()).await?;
    let record = service::record_json(&s.db, &bid, true).await;
    Ok(Json(json!({ "bid": record })))
}
