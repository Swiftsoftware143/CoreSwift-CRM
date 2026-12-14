//! WHAT STILL NEEDS A REPLY — the third roadmap idea (David 2026-12-13).
//!
//! The product already stores every inbound message. The thing an owner cannot see is which of them
//! NOBODY HAS ANSWERED YET, because that is a relationship between two rows and not a column on one.
//!
//! The definition here is deliberately narrow and defensible, and it is stated in the response so the
//! screen never implies more than it measured:
//!
//! * an INBOUND message in the inbox (spam and trash are not "needs a reply");
//! * that arrived inside the window the caller asked for (default 7 days);
//! * whose sender has NO outbound message from this mailbox afterwards — the reply is matched on the
//!   sender's address appearing in a sent message's recipients;
//! * grouped by sender, because three unanswered emails from one customer is ONE conversation to
//!   answer, not three chores.
//!
//! It is computed on read. A stored table would need a nightly job to keep it true, and a stale "you
//! have 4 waiting" is worse than a number that takes 40ms to compute.

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Query, State},
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct NeedsReplyQuery {
    /// How far back to look, in days. Defaults to 7; clamped to 1..90 so a typo cannot scan a decade.
    pub days: Option<i64>,
}

pub async fn needs_reply(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<NeedsReplyQuery>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let days = q.days.unwrap_or(7).clamp(1, 90);

    let rows: Vec<(String, String, i64, chrono::DateTime<chrono::Utc>, chrono::DateTime<chrono::Utc>, Vec<String>)> =
        sqlx::query_as(
            "SELECT m.from_address, \
                    coalesce(nullif(m.from_name, ''), ''), \
                    count(*)::int8, \
                    min(m.received_at), \
                    max(m.received_at), \
                    (array_agg(coalesce(nullif(m.subject, ''), '(no subject)') ORDER BY m.received_at DESC))[1:3] \
               FROM private_email_messages m \
              WHERE m.tenant_id = $1 \
                AND m.direction = 'inbound' \
                AND (m.folder = 'inbox' OR m.folder LIKE 'inbox/%') \
                AND m.received_at >= now() - make_interval(days => $2::int) \
                AND NOT EXISTS ( \
                        SELECT 1 FROM private_email_messages r \
                         WHERE r.tenant_id = $1 \
                           AND r.direction = 'outbound' \
                           AND r.received_at > m.received_at \
                           AND (r.to_address ILIKE '%' || m.from_address || '%' \
                                OR r.cc_address ILIKE '%' || m.from_address || '%')) \
              GROUP BY m.from_address, m.from_name \
              ORDER BY max(m.received_at) DESC \
              LIMIT 50",
        )
        .bind(tid)
        // `days` is an i64 in Rust; make_interval(days => …) is declared int4, so an uncast bigint bind is a
        // 42883 at run time (measured live 2026-12-13: GET /api/mail/needs-reply answered 500 Database error).
        .bind(days as i32)
        .fetch_all(&s.db)
        .await
        .map_err(AppError::Database)?;

    let threads: Vec<_> = rows
        .into_iter()
        .map(
            |(from_address, from_name, count, oldest, newest, subjects)| {
                let waiting_days = (chrono::Utc::now() - newest).num_days();
                json!({
                    "from_address": from_address,
                    "from_name": from_name,
                    "waiting_messages": count,
                    "first_waiting": oldest,
                    "last_waiting": newest,
                    "waiting_days": waiting_days,
                    "subjects": subjects,
                })
            },
        )
        .collect();

    let total: i64 = threads
        .iter()
        .map(|t| {
            t.get("waiting_messages")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0)
        })
        .sum();

    Ok(Json(json!({
        "days": days,
        "threads": threads,
        "thread_count": threads.len(),
        "waiting_messages": total,
        "how_this_is_measured": format!(
            "Inbound messages in the inbox from the last {days} day(s) whose sender has no reply from this mailbox \
             afterwards, grouped by sender. Spam and trash are excluded. A thread drops off the moment a reply \
             is sent."
        ),
        "empty_means": "Nobody is waiting on a reply inside this window.",
    })))
}
