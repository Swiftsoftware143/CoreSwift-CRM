//! Internal list member operations — no JWT, validated by x-internal-key
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use serde_json::json;
use uuid::Uuid;

use crate::errors::{ApiResult, AppError};
use crate::AppState;

pub async fn internal_add_member(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(list_id): Path<Uuid>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let key = headers
        .get("x-internal-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let expected = s.config.internal_sync_key.clone();
    // config.rs defaults INTERNAL_SYNC_KEY to "", and an unset key would then authenticate an
    // empty x-internal-key header. Refuse when this server has no key configured (fail closed).
    if expected.is_empty() || key != expected {
        return Err(AppError::Unauthorized);
    }

    let tenant_id = req
        .get("tenant_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| AppError::BadRequest("tenant_id required".into()))?;

    let contact_id = req
        .get("contact_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| AppError::BadRequest("contact_id required".into()))?;

    sqlx::query(
        "INSERT INTO list_members(id, list_id, contact_id, tenant_id, added_manually) VALUES($1, $2, $3, $4, true) ON CONFLICT (list_id, contact_id) DO NOTHING"
    )
    .bind(Uuid::new_v4())
    .bind(list_id)
    .bind(contact_id)
    .bind(tenant_id)
    .execute(&s.db)
    .await
    .map_err(AppError::Database)?;

    Ok((
        StatusCode::CREATED,
        Json(
            json!({"status": "added", "list_id": list_id.to_string(), "contact_id": contact_id.to_string()}),
        ),
    ))
}

/// `POST /api/internal/lists` — CREATE A LIST for a workspace, with no JWT.
///
/// WHY IT EXISTS: Multi-Directory (and any sibling that provisions lists) stores each tenant's list
/// ids but NOT its auth token, so a BACKFILL — the fourth list, "Community Members", for workspaces
/// that already exist — has no session to create it with. Built exactly like
/// `POST /api/internal/tags` ("create tag internal"): the shared `x-internal-key` is the credential,
/// the tenant is named in the body, and an existing list of that name answers with ITS id so a
/// re-run is harmless.
pub async fn internal_create_list(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let key = headers
        .get("x-internal-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let expected = s.config.internal_sync_key.clone();
    // The same rule as every other internal door: an unset key never authenticates an empty header.
    if expected.is_empty() || key != expected {
        return Err(AppError::Unauthorized);
    }

    let tenant_id = req
        .get("tenant_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| AppError::BadRequest("tenant_id required".into()))?;
    let name = req
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    // `lists.name` is varchar(255) and a NUL byte reached the INSERT as a 500 in the public door;
    // the same hygiene runs here so an internal caller is told which field is wrong.
    let name = crate::security::free_text::single_line(&name, "Name", 255)?;

    // The workspace must exist: a list for a tenant nobody created is a row nothing can ever use.
    let exists: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .fetch_optional(&s.db)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(format!("Tenant {tenant_id} not found")));
    }

    // IDEMPOTENT: a backfill that runs twice must not make two lists of the same name.
    let existing: Option<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM lists WHERE tenant_id = $1 AND lower(name) = lower($2) LIMIT 1",
    )
    .bind(tenant_id)
    .bind(&name)
    .fetch_optional(&s.db)
    .await?;
    if let Some((id,)) = existing {
        return Ok((StatusCode::OK, Json(json!({ "id": id, "created": false }))));
    }

    // THE LIST AND ITS WELCOME AUTOMATION ARE ONE WRITE (David, 2026-12-11) — the same pair the
    // console's own create door commits, so a list minted by a backfill is not a half-built list.
    let mut tx = s.db.begin().await?;
    let id = Uuid::new_v4();
    let inserted: Result<Uuid, sqlx::Error> = sqlx::query_scalar(
        "INSERT INTO lists (id, tenant_id, name, description, list_type) VALUES ($1,$2,$3,'','static') RETURNING id",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(&name)
    .fetch_one(&mut *tx)
    .await;
    let id = match inserted {
        Ok(id) => id,
        Err(e) => {
            // A concurrent call created it first: answer with that row rather than failing a backfill.
            if let sqlx::Error::Database(ref d) = e {
                if d.constraint() == Some("idx_lists_name_tenant") {
                    tx.rollback().await.ok();
                    let existing: Option<(Uuid,)> = sqlx::query_as(
                        "SELECT id FROM lists WHERE tenant_id = $1 AND lower(name) = lower($2) LIMIT 1",
                    )
                    .bind(tenant_id)
                    .bind(&name)
                    .fetch_optional(&s.db)
                    .await?;
                    if let Some((id,)) = existing {
                        return Ok((StatusCode::OK, Json(json!({ "id": id, "created": false }))));
                    }
                }
            }
            return Err(AppError::Database(e));
        }
    };
    // NO WELCOME IS MINTED FOR A LIST (kanban t_13b56431): one welcome per ACCOUNT, never per list.
    tx.commit().await?;

    tracing::info!(list = %id, tenant = %tenant_id, name = %name, "internal list created");
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "created": true })),
    ))
}

pub fn router() -> axum::Router<AppState> {
    use axum::routing::post;
    axum::Router::new()
        .route("/", post(internal_create_list))
        .route("/:list_id/members", post(internal_add_member))
}
