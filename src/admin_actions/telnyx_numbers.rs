//! Where a shared-account Telnyx number routes (kanban t_5fe3ab07).
//!
//! On the shared FLEET Telnyx account every workspace sends from a number the operator attached to
//! it. That attachment IS `telnyx_numbers`: the one row that says "a text to this number belongs to
//! that workspace". The workspace's own screen can only list and detach; attaching a number is the
//! operator's job here, and the number must really exist on the fleet account before it is stored
//! (Telnyx's own list is asked, so an attachment can never point at a number nobody owns).
//!
//! `GET    /api/admin/telnyx-numbers`      — every active attachment with its workspace.
//! `POST   /api/admin/telnyx-numbers`      — attach an existing fleet number to a workspace
//!                                            (or move it there from another workspace).
//! `DELETE /api/admin/telnyx-numbers/:id`  — detach it (nothing is released at Telnyx).
//!
//! Platform-operator only: sits on the admin router behind `require_platform_admin_middleware`
//! and runs in the declared Service scope (`admin_service_scope`).

use axum::{
    extract::{Path, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::errors::AppError;
use crate::telnyx::handlers::platform_telnyx_key;
use crate::AppState;

#[derive(Debug, Deserialize)]
pub struct AssignNumber {
    pub number: String,
    /// The workspace that should receive the texts sent to this number.
    pub tenant_slug: String,
    #[serde(default)]
    pub friendly_name: Option<String>,
}

fn normalize(number: &str) -> String {
    let trimmed = number.trim();
    if trimmed.starts_with('+') {
        trimmed.to_string()
    } else {
        format!("+{trimmed}")
    }
}

/// `GET /api/admin/telnyx-numbers`
pub async fn list(State(state): State<AppState>) -> Result<Json<Value>, AppError> {
    let rows: Vec<(Uuid, String, Option<String>, Uuid, String, String)> = sqlx::query_as(
        "SELECT n.id, n.phone_number, n.friendly_name, n.tenant_id, \
                COALESCE(t.name, '') AS tenant_name, COALESCE(t.slug, '') AS tenant_slug \
           FROM telnyx_numbers n LEFT JOIN tenants t ON t.id = n.tenant_id \
          WHERE n.is_active = true ORDER BY n.phone_number ASC",
    )
    .fetch_all(&state.db)
    .await?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(
            |(id, number, friendly, tenant_id, tenant_name, tenant_slug)| {
                json!({
                    "id": id,
                    "phone_number": number,
                    "friendly_name": friendly,
                    "tenant_id": tenant_id,
                    "tenant_name": tenant_name,
                    "tenant_slug": tenant_slug,
                })
            },
        )
        .collect();
    Ok(Json(json!({ "count": items.len(), "items": items })))
}

/// `POST /api/admin/telnyx-numbers` — attach (or move) an existing fleet number to a workspace.
pub async fn assign(
    State(state): State<AppState>,
    Json(req): Json<AssignNumber>,
) -> Result<Json<Value>, AppError> {
    let number = normalize(&req.number);
    let slug = req.tenant_slug.trim().to_string();
    if number.trim_matches('+').is_empty() {
        return Err(AppError::Validation("A phone number is required.".into()));
    }
    if slug.is_empty() {
        return Err(AppError::Validation(
            "A workspace slug is required — a number with no workspace routes nowhere.".into(),
        ));
    }

    let tenant: Option<(Uuid, String)> =
        sqlx::query_as("SELECT id, name FROM tenants WHERE slug = $1")
            .bind(&slug)
            .fetch_optional(&state.db)
            .await?;
    let Some((tenant_id, tenant_name)) = tenant else {
        return Err(AppError::NotFound(format!(
            "No workspace has the slug '{slug}', so nothing was attached."
        )));
    };

    // The number must exist on the FLEET account. Asked of Telnyx itself: an attachment that
    // points at a number nobody owns would silently swallow every text sent to it.
    let key = platform_telnyx_key(&state.db).await?.ok_or_else(|| {
        AppError::ServiceUnavailable(
            "The fleet Telnyx API key is not configured yet — save it in Platform -> Telnyx before \
             attaching a number."
                .into(),
        )
    })?;
    let url = format!(
        "{}/v2/phone_numbers?filter[phone_number]={}",
        state.config.telnyx_api_base,
        number.replace('+', "%2B")
    );
    let resp = reqwest::Client::new()
        .get(&url)
        .header("Authorization", format!("Bearer {key}"))
        .send()
        .await
        .map_err(|e| {
            AppError::ServiceUnavailable(format!(
                "Telnyx could not be reached to confirm the number ({e}); nothing was attached."
            ))
        })?;
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(AppError::ServiceUnavailable(format!(
            "Telnyx answered HTTP {} when asked about {}; nothing was attached.",
            status.as_u16(),
            number
        )));
    }
    let on_account = body
        .pointer("/data")
        .and_then(|d| d.as_array())
        .map(|a| {
            a.iter().any(|item| {
                item.pointer("/phone_number")
                    .or_else(|| item.pointer("/attributes/phone_number"))
                    .and_then(|v| v.as_str())
                    .map(|p| p == number)
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false);
    if !on_account {
        return Err(AppError::Validation(format!(
            "Telnyx does not list {number} on the fleet account, so nothing was attached. Buy the \
             number in Telnyx Mission Control first, then attach it here."
        )));
    }

    // `telnyx_numbers` carries UNIQUE (phone_number, is_active): at most one ACTIVE and one
    // INACTIVE row per number. An existing row — attached or detached — is re-used, never
    // duplicated: a second INSERT would 500 on that index the first time a number is detached and
    // attached again (measured live 2026-12-23, the `DETACH 500` this comment replaces).
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM telnyx_numbers WHERE phone_number = $1 \
          ORDER BY is_active DESC, updated_at DESC LIMIT 1",
    )
    .bind(&number)
    .fetch_optional(&state.db)
    .await?;
    let was_existing = existing.is_some();

    let id = match existing {
        Some(id) => {
            sqlx::query(
                "UPDATE telnyx_numbers SET tenant_id = $1, is_active = true, \
                        friendly_name = COALESCE($2, friendly_name), updated_at = NOW() \
                  WHERE id = $3",
            )
            .bind(tenant_id)
            .bind(&req.friendly_name)
            .bind(id)
            .execute(&state.db)
            .await?;
            id
        }
        None => {
            let id = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO telnyx_numbers (id, tenant_id, phone_number, friendly_name, provider, is_active) \
                 VALUES ($1, $2, $3, $4, 'telnyx', true)",
            )
            .bind(id)
            .bind(tenant_id)
            .bind(&number)
            .bind(&req.friendly_name)
            .execute(&state.db)
            .await?;
            id
        }
    };

    tracing::info!(
        %tenant_id, %number,
        "fleet Telnyx number attached to workspace {}",
        tenant_name
    );

    Ok(Json(json!({
        "id": id,
        "phone_number": number,
        "tenant_id": tenant_id,
        "tenant_slug": slug,
        "tenant_name": tenant_name,
        "attached": true,
        "moved": was_existing,
    })))
}

/// `DELETE /api/admin/telnyx-numbers/:id` — detach. Nothing is released at Telnyx.
pub async fn unassign(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    // Detach = the row goes. `telnyx_numbers` is UNIQUE (phone_number, is_active), so leaving an
    // inactive row behind made the NEXT detach of the same number 500 on that index; nothing reads
    // an inactive row (the tenant list shows attached numbers only) and the activity stream keeps
    // the audit record.
    let number: Option<String> = sqlx::query_scalar(
        "DELETE FROM telnyx_numbers WHERE id = $1 AND is_active = true RETURNING phone_number",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some(number) = number else {
        return Err(AppError::NotFound(
            "No active number attachment with that id — nothing was detached.".into(),
        ));
    };
    tracing::info!(%id, %number, "fleet Telnyx number detached from its workspace");
    Ok(Json(
        json!({ "detached": true, "id": id, "phone_number": number }),
    ))
}
