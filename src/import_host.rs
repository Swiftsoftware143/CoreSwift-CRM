//! THE UPLOAD IMPORTER'S HOST SIDE (David, 2026-12-30) — the "Switch to CoreSwift" wizard.
//!
//! `crates/coreswift-import` is a drop-in crate written without sight of CoreSwift. This file is
//! where CoreSwift plugs into it, exactly the way `canvas_host.rs` does for the automation canvas:
//!
//!   * `boot_checks()` — run at startup. It asks the crate what does not match this database
//!     (`verify()`), logs every mismatch, and finishes any import a restart interrupted
//!     (`resume()`). A mismatch is LOGGED, not fatal: a boot that refuses would take the whole app
//!     down over an importer, and the wizard answers "not available" instead.
//!   * `import_account_mw` — puts the workspace and person on the request from the VERIFIED SESSION
//!     (never from anything the browser sends), for the roles that may manage contacts.
//!   * `router()` — the crate's routes + that middleware, wired behind CoreSwift's own auth.

use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;
use sqlx::PgPool;
use uuid::Uuid;

/// Roles that may manage contacts, so they may import them. Matches the rest of the console: an
/// account owner or admin, an agency admin, or a manager. A plain member cannot run an import.
pub fn may_import(role: &str) -> bool {
    matches!(
        role,
        "owner" | "account_owner" | "admin" | "agency_admin" | "manager" | "impersonated"
    )
}

/// Startup: does the importer match this database, and is there an interrupted import to finish?
/// Never fails the boot — it logs, in words an operator can act on.
pub async fn boot_checks(db: &PgPool) {
    match coreswift_import::verify(db).await {
        Ok(list) if list.is_empty() => {
            tracing::info!("importer: the database matches the importer's expectations");
        }
        Ok(list) => {
            tracing::warn!(
                problems = ?list,
                "importer: the wizard does not match this database — fix src/schema.rs in crates/coreswift-import"
            );
        }
        Err(e) => tracing::warn!(error = ?e, "importer: the startup check could not run"),
    }
    if let Err(e) = coreswift_import::resume(db).await {
        tracing::warn!(error = ?e, "importer: an interrupted import could not be resumed");
    }
}

/// The account, from the session our own `auth_middleware` already verified. Refuses a signed-in
/// person whose role may not manage contacts — the importer can create thousands of rows.
pub async fn import_account_mw(mut req: Request, next: Next) -> Response {
    let claims = req.extensions().get::<crate::auth::Claims>().cloned();
    let Some(claims) = claims else {
        return crate::errors::AppError::Unauthorized.into_response();
    };
    if !may_import(&claims.role) {
        return (
            axum::http::StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({
                "error": true,
                "message": "Importing contacts is for an account owner, an admin or a manager."
            })),
        )
            .into_response();
    }
    let (Ok(tenant_id), user_id) = (
        Uuid::parse_str(&claims.aid),
        Uuid::parse_str(&claims.sub).ok(),
    ) else {
        return crate::errors::AppError::Unauthorized.into_response();
    };
    req.extensions_mut().insert(coreswift_import::Account {
        tenant_id,
        user_id,
    });
    next.run(req).await
}

use axum::response::IntoResponse;
