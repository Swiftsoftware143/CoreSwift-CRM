//! WHO ELSE IS HERE (audit gap 2.11) — the collision warning on tickets and inbox conversations.
//!
//! A console that has a ticket or a message open says so every few seconds. The answer names everyone
//! else on the same conversation and who of them is typing a reply. Rows are short-lived on purpose:
//! nobody has to "leave" for the warning to clear, closing a laptop is enough.
//!
//! One conversation, two views: a ticket that came from the inbox and the message behind it are the
//! same conversation, so presence is looked up through that link in both directions.
//!
//! [`replying_now`] is what the reply doors ask before they send. They only ask when the caller sets
//! `check_collision`, so an automation, an API key or an agent is never held up by a person typing.

use axum::{
    extract::{Extension, Path, State},
    middleware, routing, Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// Someone not heard from for this long has left. The console reports every 5 seconds.
pub const VIEWING_SECS: i32 = 20;
/// A pause this long means they stopped typing.
pub const TYPING_SECS: i32 = 10;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", routing::post(heartbeat))
        .route("/:kind/:id", routing::delete(leave))
}

pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state,
        crate::auth::middleware::auth_middleware,
    ))
}

#[derive(Debug, Deserialize)]
pub struct Heartbeat {
    /// `ticket` or `message`
    pub kind: String,
    pub id: Uuid,
    #[serde(default)]
    pub typing: bool,
}

#[derive(Debug, Clone, serde::Serialize, sqlx::FromRow, PartialEq, Eq)]
pub struct Person {
    pub user_id: Uuid,
    pub name: String,
    pub typing: bool,
}

fn ids(c: &Claims) -> Result<(Uuid, Uuid), AppError> {
    let tenant = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let user = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    Ok((tenant, user))
}

/// May this person see this conversation at all? The same rule the ticket and the inbox apply: an
/// account admin sees everything, a member sees what is theirs. Refused as "not found", so asking
/// cannot be used to learn that a conversation exists.
async fn visible(
    db: &PgPool,
    tenant: Uuid,
    user: Uuid,
    admin: bool,
    kind: &str,
    id: Uuid,
) -> Result<bool, AppError> {
    let ok: bool = match kind {
        "ticket" => {
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM tickets t WHERE t.id = $1 AND t.tenant_id = $2
                    AND ($4 OR t.assigned_to = $3 OR EXISTS (SELECT 1 FROM private_email_messages m
                         WHERE m.ticket_id = t.id AND m.assigned_user_id = $3)))",
            )
            .bind(id)
            .bind(tenant)
            .bind(user)
            .bind(admin)
            .fetch_one(db)
            .await?
        }
        "message" => {
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM private_email_messages m
                  WHERE m.id = $1 AND m.tenant_id = $2 AND ($4 OR m.assigned_user_id = $3))",
            )
            .bind(id)
            .bind(tenant)
            .bind(user)
            .bind(admin)
            .fetch_one(db)
            .await?
        }
        _ => {
            return Err(AppError::BadRequest(
                "kind is either 'ticket' or 'message'".into(),
            ))
        }
    };
    Ok(ok)
}

/// Everyone else on this conversation right now, typing first.
pub async fn others(
    db: &PgPool,
    tenant: Uuid,
    kind: &str,
    id: Uuid,
    me: Uuid,
) -> Result<Vec<Person>, sqlx::Error> {
    sqlx::query_as(
        "WITH same AS (
             SELECT $2::text AS kind, $3::uuid AS id
             UNION SELECT 'message', m.id FROM private_email_messages m
              WHERE $2 = 'ticket' AND m.ticket_id = $3 AND m.tenant_id = $1
             UNION SELECT 'ticket', m.ticket_id FROM private_email_messages m
              WHERE $2 = 'message' AND m.id = $3 AND m.tenant_id = $1 AND m.ticket_id IS NOT NULL
             UNION SELECT 'message', o.id FROM private_email_messages m
                     JOIN private_email_messages o ON o.ticket_id = m.ticket_id AND o.tenant_id = $1
              WHERE $2 = 'message' AND m.id = $3 AND m.tenant_id = $1
         )
         SELECT u.id AS user_id, COALESCE(NULLIF(btrim(u.name), ''), u.email)::text AS name,
                COALESCE(bool_or(p.typing_until > now()), false) AS typing
           FROM conversation_presence p
           JOIN same ON same.kind = p.kind AND same.id = p.item_id
           JOIN users u ON u.id = p.user_id AND u.is_active
          WHERE p.tenant_id = $1 AND p.user_id <> $4
            AND p.seen_at > now() - make_interval(secs => $5)
          GROUP BY u.id, u.name, u.email
          ORDER BY typing DESC, name",
    )
    .bind(tenant)
    .bind(kind)
    .bind(id)
    .bind(me)
    .bind(f64::from(VIEWING_SECS))
    .fetch_all(db)
    .await
}

pub async fn record(
    db: &PgPool,
    tenant: Uuid,
    kind: &str,
    id: Uuid,
    user: Uuid,
    typing: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO conversation_presence (tenant_id, kind, item_id, user_id, seen_at, typing_until)
         VALUES ($1, $2, $3, $4, now(), CASE WHEN $5 THEN now() + make_interval(secs => $6) END)
         ON CONFLICT (tenant_id, kind, item_id, user_id)
         DO UPDATE SET seen_at = now(), typing_until = EXCLUDED.typing_until",
    )
    .bind(tenant)
    .bind(kind)
    .bind(id)
    .bind(user)
    .bind(typing)
    .bind(f64::from(TYPING_SECS))
    .execute(db)
    .await
    .map(|_| ())
}

/// The sentence a reply door answers with when somebody else is mid-reply, or `None` to go ahead.
pub async fn replying_now(
    db: &PgPool,
    tenant: Uuid,
    kind: &str,
    id: Uuid,
    me: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    let typing: Vec<String> = others(db, tenant, kind, id, me)
        .await?
        .into_iter()
        .filter(|p| p.typing)
        .map(|p| p.name)
        .collect();
    Ok(match typing.as_slice() {
        [] => None,
        [one] => Some(format!(
            "{one} is writing a reply right now. Send yours anyway?"
        )),
        many => Some(format!(
            "{} are writing replies right now. Send yours anyway?",
            many.join(" and ")
        )),
    })
}

/// Drop rows nobody can still be behind. Called from the worker.
pub async fn sweep(db: &PgPool) {
    if let Err(e) = sqlx::query(
        "DELETE FROM conversation_presence WHERE seen_at < now() - interval '10 minutes'",
    )
    .execute(db)
    .await
    {
        tracing::warn!(error = %e, "presence: the sweep failed");
    }
}

/// POST /api/presence — "I have this open" (and, with `typing`, "I am writing"). Answers who else is.
pub async fn heartbeat(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<Heartbeat>,
) -> ApiResult<Json<Value>> {
    let (tenant, user) = ids(&c)?;
    let admin = crate::auth::middleware::is_account_admin(&c.role);
    if !visible(&s.db, tenant, user, admin, &b.kind, b.id).await? {
        return Err(AppError::NotFound("Conversation not found".into()));
    }
    record(&s.db, tenant, &b.kind, b.id, user, b.typing).await?;
    let others = others(&s.db, tenant, &b.kind, b.id, user).await?;
    Ok(Json(json!({ "others": others, "every_seconds": 5 })))
}

/// DELETE /api/presence/:kind/:id — I closed it.
pub async fn leave(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path((kind, id)): Path<(String, Uuid)>,
) -> ApiResult<Json<Value>> {
    let (tenant, user) = ids(&c)?;
    sqlx::query(
        "DELETE FROM conversation_presence
          WHERE tenant_id = $1 AND kind = $2 AND item_id = $3 AND user_id = $4",
    )
    .bind(tenant)
    .bind(&kind)
    .bind(id)
    .bind(user)
    .execute(&s.db)
    .await?;
    Ok(Json(json!({ "ok": true })))
}
