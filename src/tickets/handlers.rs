use axum::{
    extract::{Extension, Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use serde::Serialize;
use serde_json::json;
use sqlx::FromRow;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

use super::models::*;

// ── Ticket CRUD ──────────────────────────────────────────────────────────

/// GET /api/tickets
pub async fn list_tickets(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<TicketListQuery>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let limit = q.limit.unwrap_or(50).min(100);
    let offset = q.offset.unwrap_or(0);
    // A message filed from the PUBLIC contact page has no workspace (2026-11-06), so no tenant owns it
    // and the workspace-scoped read below could never show it to the one person who can answer. A
    // platform admin's queue therefore ALSO carries those rows; a tenant still sees strictly its own,
    // so nothing widens across workspaces.
    let is_platform = crate::auth::platform_admin::is_platform_admin(&s.db, &c.sub).await?;
    // who "mine" means: the caller, from the session rather than from a query parameter, so a request
    // cannot ask for somebody else's view by naming them.
    let assignee = Uuid::parse_str(&c.sub).ok();
    // A MEMBER DOES NOT GET THE WHOLE DESK (kanban B204, 2026-11-21). The invite flow promises a
    // teammate their own work; without this, anyone invited to an account could read every customer
    // conversation in it. The role decides, not the query string, so ?view=all cannot widen it, and an
    // owner/admin keeps every view they had.
    let is_admin = crate::auth::middleware::is_account_admin(&c.role);
    let effective_view: Option<String> = if is_admin {
        q.view.clone()
    } else {
        Some("mine".to_string())
    };

    let tickets = sqlx::query_as::<_, Ticket>(
        r#"SELECT id, tenant_id, subject, description, status, priority, assigned_to, contact_id,
                  number, ai_state, first_response_due, first_responded_at, resolution_due, solved_at,
                  created_at, updated_at, source, contact_email,
                  CASE
                    WHEN tenant_id IS NULL THEN COALESCE(NULLIF(contact_name, ''), 'Website visitor')
                    ELSE contact_name
                  END AS contact_name
           FROM tickets
           WHERE (tenant_id = $1 OR ($7 AND tenant_id IS NULL))
             -- A PLAN REQUEST IS NOT A SUPPORT CONVERSATION (2026-12-03): these rows live in the
             -- plan-request queue (`/api/v1/admin/plan-requests`, own view `/api/v1/plan-requests`),
             -- and since a signup's ask now carries its workspace id they would otherwise appear
             -- here as a ticket nobody opened.
             AND source <> 'plan_request'
             AND ($2::text IS NULL OR status = $2)
             AND ($3::text IS NULL OR priority = $3)
             AND ($4::uuid IS NULL OR contact_id = $4)
             AND ($10::text IS NULL OR lower(contact_email) = lower($10))
             -- ── SEARCH (David, 2026-11-14) ────────────────────────────────────────────────
             -- One box for the two questions a desk is actually asked: "where is ticket 42?" and "what has
             -- this person sent?". The number arm uses a CASE so the cast only happens when the text really
             -- is a number — an OR chain does not promise which side is evaluated, and a cast of "dana"
             -- would be a 500 instead of an empty result.
             AND (
               $11::text IS NULL
               OR number = CASE WHEN $11 ~ '^[#]?[0-9]+$' THEN replace($11, '#', '')::int ELSE NULL END
               OR ('cs-' || coalesce(number::text, '')) = lower($11)
               OR lower(coalesce(contact_email, '')) LIKE '%' || lower($11) || '%'
               OR lower(coalesce(contact_name, '')) LIKE '%' || lower($11) || '%'
               OR lower(subject) LIKE '%' || lower($11) || '%'
             )
             -- ── THE VIEWS AN AGENT ACTUALLY WORKS FROM (David, 2026-11-14) ────────────────
             -- One predicate list rather than a query per view, so every view is scoped by the same
             -- tenant clause above it: a new view cannot accidentally forget the account.
             AND (
               $8::text IS NULL OR $8::text = 'all'
               -- WHO OWNS THIS is one question with two places to answer it: the ticket's own owner
               -- (the only place a hand-raised ticket can hold one) and the shared inbox's assignment
               -- on the conversation behind it, which is where assignment actually happens today. Read
               -- through both, or "My open" would be empty for every ticket assigned in the inbox —
               -- the exact drift the one-conversation-two-views rule exists to prevent.
               OR ($8::text = 'mine' AND (
                     assigned_to = $9::uuid
                     OR EXISTS (SELECT 1 FROM private_email_messages m
                                 WHERE m.ticket_id = tickets.id AND m.assigned_user_id = $9::uuid)
                   ))
               OR ($8::text = 'unassigned' AND assigned_to IS NULL AND NOT EXISTS (
                     SELECT 1 FROM private_email_messages m
                      WHERE m.ticket_id = tickets.id AND m.assigned_user_id IS NOT NULL
                   ))
               OR ($8::text = 'waiting'    AND status = 'pending')
               OR ($8::text = 'open'       AND status IN ('new', 'open', 'on_hold'))
               OR ($8::text = 'ai'         AND ai_state = 'handed_off')
               -- "Due soon" is the first-response clock: unanswered, still in the queue, and inside the
               -- next four hours. A ticket already breached is included, because work does not stop
               -- being late the moment it is late.
               OR ($8::text = 'due'        AND first_responded_at IS NULL
                                           AND first_response_due IS NOT NULL
                                           AND status IN ('new', 'open', 'pending', 'on_hold')
                                           AND first_response_due <= NOW() + INTERVAL '4 hours')
             )
           ORDER BY
             -- the due view is a work queue: the deadline decides the order, not the priority word
             CASE WHEN $8::text = 'due' THEN first_response_due END ASC NULLS LAST,
             CASE priority
               WHEN 'urgent' THEN 0
               WHEN 'high' THEN 1
               WHEN 'medium' THEN 2
               WHEN 'low' THEN 3
             END,
             created_at DESC
           LIMIT $5 OFFSET $6"#,
    )
    .bind(tid)
    .bind(&q.status)
    .bind(&q.priority)
    .bind(&q.contact_id)
    .bind(limit)
    .bind(offset)
    .bind(is_platform)
    .bind(&effective_view)
    .bind(assignee)
    .bind(&q.contact_email)
    .bind(q.q.as_deref().map(str::trim).filter(|v| !v.is_empty()))
    .fetch_all(&s.db)
    .await?;

    // ── ONE CONVERSATION, TWO VIEWS (kanban t_5f314e9a) ──────────────────────────────────────────
    // The assignment lives on the CONVERSATION (`private_email_messages.assigned_user_id`) — the
    // same object the shared inbox writes — and a ticket that came from a message carries no second
    // copy of it. This attaches who is working each ticket by reading that ONE column through the
    // link (`private_email_messages.ticket_id`), so the inbox and the work queue can never disagree
    // about who owns a thread. A ticket raised by hand (no conversation behind it) has no member
    // assignment to show, and says so with `null` rather than an invented name.
    let ids: Vec<Uuid> = tickets.iter().map(|t| t.id).collect();
    let assigned = assigned_members_for(&s.db, &ids).await?;
    let tickets_json: Vec<serde_json::Value> = tickets
        .into_iter()
        .map(|t| {
            let mut v = serde_json::to_value(&t).unwrap_or(serde_json::Value::Null);
            v["assigned_member"] = assigned
                .get(&t.id)
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            v
        })
        .collect();

    Ok(Json(json!({
        "tickets": tickets_json,
        "count": tickets_json.len(),
        // CS-22 — the customer-facing portal URL, derived on the server from the tenant on the
        // token so no front end has to hardcode an account id. The customer signs in there with
        // their address plus this ticket's reference (the first 8 characters of its id).
        "portal_url": format!("/s/{tid}/support"),
        "portal_reference_hint": "the first 8 characters of a ticket id"
    })))
}

/// Who is working each of these tickets, read from the CONVERSATION they came from.
///
/// One query for a whole page of tickets: `DISTINCT ON` picks the newest linked message per ticket,
/// which is the conversation's current owner (a thread that was assigned and reassigned keeps its
/// latest answer). A removed teammate is not reported — their assignment is cleared on removal, and
/// an inactive row would otherwise still paint as "worked by somebody who cannot sign in".
async fn assigned_members_for(
    db: &sqlx::PgPool,
    ticket_ids: &[Uuid],
) -> Result<std::collections::HashMap<Uuid, serde_json::Value>, AppError> {
    let mut out = std::collections::HashMap::new();
    if ticket_ids.is_empty() {
        return Ok(out);
    }
    // TWO SOURCES, ONE ANSWER (measured 2026-11-21): a conversation records its owner on the newest
    // linked message, and a ticket raised by hand records it on `tickets.assigned_to`. Reading only the
    // message source meant an operator who assigned a hand-raised ticket saw the column stay EMPTY —
    // a stored assignment that painted as nothing, which is the silent-no-op class. The message still
    // wins for a real conversation (that is where a reply is answered from); the ticket's own column is
    // the fallback when there is no conversation behind it.
    let rows = sqlx::query(
        r#"SELECT DISTINCT ON (x.ticket_id) x.ticket_id, x.user_id, x.name, x.email
             FROM (
                   SELECT m.ticket_id, u.id AS user_id, u.name, u.email, 0 AS rank,
                          m.received_at AS at
                     FROM private_email_messages m
                     JOIN users u ON u.id = m.assigned_user_id
                    WHERE m.ticket_id = ANY($1) AND u.is_active = true
                   UNION ALL
                   SELECT t.id AS ticket_id, u.id AS user_id, u.name, u.email, 1 AS rank,
                          t.updated_at AS at
                     FROM tickets t
                     JOIN users u ON u.id = t.assigned_to
                    WHERE t.id = ANY($1) AND u.is_active = true
             ) x
            ORDER BY x.ticket_id, x.rank, x.at DESC"#,
    )
    .bind(ticket_ids)
    .fetch_all(db)
    .await?;

    for r in rows {
        let ticket_id: Uuid = sqlx::Row::get(&r, "ticket_id");
        let name: String = sqlx::Row::try_get(&r, "name").unwrap_or_default();
        out.insert(
            ticket_id,
            json!({
                "id": sqlx::Row::try_get::<Uuid, _>(&r, "user_id").ok(),
                "name": name,
                "email": sqlx::Row::try_get::<Option<String>, _>(&r, "email").ok().flatten(),
            }),
        );
    }
    Ok(out)
}

/// GET /api/tickets/:id
pub async fn get_ticket(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(ticket_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let ticket =
        sqlx::query_as::<_, Ticket>("SELECT * FROM tickets WHERE id = $1 AND tenant_id = $2")
            .bind(ticket_id)
            .bind(tid)
            .fetch_optional(&s.db)
            .await?
            .ok_or_else(|| AppError::NotFound("Ticket not found".into()))?;
    // The same rule as the list, enforced per row: a member reads the tickets that are theirs. A
    // ticket they do not own answers NotFound, not Forbidden — telling them a conversation exists but
    // is someone else's would leak the queue.
    if !crate::auth::middleware::is_account_admin(&c.role) {
        let mine: Option<Uuid> = Uuid::parse_str(&c.sub).ok();
        let owns = mine.map(|u| ticket.assigned_to == Some(u)).unwrap_or(false);
        if !owns {
            let via_inbox: Option<i32> = sqlx::query_scalar(
                "SELECT 1 FROM private_email_messages WHERE ticket_id = $1 AND assigned_user_id = $2 LIMIT 1",
            )
            .bind(ticket_id)
            .bind(mine)
            .fetch_optional(&s.db)
            .await?;
            if via_inbox.is_none() {
                return Err(AppError::NotFound("Ticket not found".into()));
            }
        }
    }

    let messages = sqlx::query_as::<_, TicketMessage>(
        "SELECT * FROM ticket_messages WHERE ticket_id = $1 ORDER BY created_at ASC",
    )
    .bind(ticket_id)
    .fetch_all(&s.db)
    .await?;

    // The SAME assignment the shared inbox writes (kanban t_5f314e9a): one conversation, two views.
    let assigned = assigned_members_for(&s.db, &[ticket_id])
        .await?
        .get(&ticket_id)
        .cloned()
        .unwrap_or(serde_json::Value::Null);

    Ok(Json(json!({
        "ticket": ticket,
        "messages": messages,
        "assigned_member": assigned,
        // The parent, the children and how many are still open (audit gap 2.12).
        "family": super::teamwork::family(&s.db, tid, ticket_id).await?
    })))
}

/// POST /api/tickets
pub async fn create_ticket(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<CreateTicketRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let priority = body.priority.unwrap_or_else(|| "medium".to_string());
    let description = body.description.unwrap_or_default();

    // The table's CHECK allows exactly these; validating here turns a constraint 500 into a 400.
    const TICKET_STATUSES: [&str; 6] = ["new", "open", "pending", "on_hold", "solved", "closed"];
    let requested_status = body
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref wanted) = requested_status {
        if !TICKET_STATUSES.contains(&wanted.as_str()) {
            return Err(AppError::BadRequest(format!(
                "unknown ticket status '{wanted}' - use one of: {}",
                TICKET_STATUSES.join(", ")
            )));
        }
    }

    let ticket = sqlx::query_as::<_, Ticket>(
        r#"INSERT INTO tickets (tenant_id, subject, description, status, priority, assigned_to, contact_id, source, contact_email, contact_name)
           VALUES ($1, $2, $3, COALESCE($10, 'open'), $4, $5, $6, COALESCE($7, 'manual'), $8, $9)
           RETURNING *"#
    )
    .bind(tid)
    .bind(&body.subject)
    .bind(&description)
    .bind(&priority)
    .bind(&body.assigned_to)
    .bind(&body.contact_id)
    .bind(&body.source)
    .bind(&body.contact_email)
    .bind(&body.contact_name)
    // B225: the status the caller asked for, or 'open' when they did not ask. An unknown status is a 400,
    // never a 500 from the table's CHECK constraint - a refusal the caller can act on. This MUST stay the
    // last bind, because the statement references it as $10.
    .bind(requested_status.as_deref())
    .fetch_one(&s.db)
    .await?;

    // ROUTED NOW, not at the next pass (audit gap 2.12): the person who typed it sees who has it.
    let norm = |v: &Option<String>| {
        v.as_deref()
            .map(|v| v.trim().to_lowercase())
            .filter(|v| !v.is_empty() && !v.contains('\0'))
    };
    sqlx::query("UPDATE tickets SET category = $2, language = $3 WHERE id = $1")
        .bind(ticket.id)
        .bind(norm(&body.category))
        .bind(norm(&body.language))
        .execute(&s.db)
        .await?;
    if let Err(e) = crate::helpdesk::routing::route(&s.db, ticket.id, false).await {
        tracing::warn!(ticket = %ticket.id, error = %e, "ticket created but not routed; the worker will try again");
    }
    let ticket = sqlx::query_as::<_, Ticket>("SELECT * FROM tickets WHERE id = $1")
        .bind(ticket.id)
        .fetch_one(&s.db)
        .await?;

    Ok((StatusCode::CREATED, Json(json!(ticket))))
}

/// PATCH /api/tickets/:id
pub async fn update_ticket(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(ticket_id): Path<Uuid>,
    Json(body): Json<UpdateTicketRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let ticket =
        sqlx::query_as::<_, Ticket>("SELECT * FROM tickets WHERE id = $1 AND tenant_id = $2")
            .bind(ticket_id)
            .bind(tid)
            .fetch_optional(&s.db)
            .await?
            .ok_or_else(|| AppError::NotFound("Ticket not found".into()))?;

    let new_subject = body.subject.unwrap_or(ticket.subject);
    let new_description = body.description.unwrap_or(ticket.description);
    let new_status = body.status.unwrap_or_else(|| ticket.status.clone());
    let new_priority = body.priority.unwrap_or(ticket.priority);
    // NAME THE VOCABULARY THE TABLE ACTUALLY HAS. Measured 2026-11-25: a status of "in_progress" — the very
    // word `/tickets/stats` reported back — answered 500 from `tickets_status_check`, which is an error an
    // operator (or an agent) cannot act on. These two lists are the constraint's own values, so a wrong
    // word is now a 400 that says which words work.
    const STATUSES: [&str; 6] = ["new", "open", "pending", "on_hold", "solved", "closed"];
    const PRIORITIES: [&str; 4] = ["low", "medium", "high", "urgent"];
    if !STATUSES.contains(&new_status.as_str()) {
        return Err(AppError::Validation(format!(
            "\"{new_status}\" is not a ticket status; use one of: {}",
            STATUSES.join(", ")
        )));
    }
    if !PRIORITIES.contains(&new_priority.as_str()) {
        return Err(AppError::Validation(format!(
            "\"{new_priority}\" is not a priority; use one of: {}",
            PRIORITIES.join(", ")
        )));
    }
    // Three states, and they must stay distinct: an id assigns, `clear_assignee` empties, and saying
    // nothing leaves the current owner alone.
    let new_assigned_to = if body.clear_assignee {
        None
    } else {
        body.assigned_to.or(ticket.assigned_to)
    };

    // `solved_at` is the ticket's own record of when it was closed, and the resolution clock reads it.
    // It is cleared when a ticket goes back into the queue, so a reopened ticket cannot carry a solve
    // time from the last time it was closed and report a negative resolution.
    // CLOSING A PARENT ASKS ABOUT ITS OPEN CHILDREN (audit gap 2.12): both changes land together or
    // neither does.
    let mut tx = s.db.begin().await?;
    if !super::teamwork::is_done(&ticket.status) || body.children.is_some() {
        super::teamwork::settle_children(
            &mut tx,
            tid,
            ticket_id,
            &new_status,
            body.children.as_deref(),
        )
        .await?;
    }
    let updated = sqlx::query_as::<_, Ticket>(
        r#"UPDATE tickets
           SET category = COALESCE($8, category), language = COALESCE($9, language), subject = $1, description = $2, status = $3, priority = $4,
               assigned_to = $5, updated_at = NOW(),
               solved_at = CASE
                   WHEN $3 IN ('solved', 'closed') THEN COALESCE(solved_at, NOW())
                   ELSE NULL
               END
           WHERE id = $6 AND tenant_id = $7
           RETURNING *"#,
    )
    .bind(&new_subject)
    .bind(&new_description)
    .bind(&new_status)
    .bind(&new_priority)
    .bind(&new_assigned_to)
    .bind(ticket_id)
    .bind(tid)
    .bind(body.category.as_deref().map(|v| v.trim().to_lowercase()))
    .bind(body.language.as_deref().map(|v| v.trim().to_lowercase()))
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    // A SOLVED TICKET IS A CANDIDATE ARTICLE (David, 2026-11-14). Queued here; drafted by the background pass;
    // published only by a person — this line does no drafting work in the request path.
    if matches!(new_status.as_str(), "solved" | "closed") {
        if let Err(e) = crate::helpdesk::learn::enqueue_on_solve(&s.db, tid, ticket_id).await {
            tracing::warn!(ticket = %ticket_id, error = %e,
                "could not queue a solved ticket for the knowledge base");
        }
    }

    Ok(Json(json!(updated)))
}

/// POST /api/tickets/:id/merge — fold another ticket's conversation into this one.
///
/// The body names the SURVIVOR (`into`), so the caller is explicit about which number the customer keeps.
#[derive(Debug, serde::Deserialize)]
pub struct MergeBody {
    pub into: uuid::Uuid,
}

pub async fn merge_ticket(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(ticket_id): Path<Uuid>,
    Json(body): Json<MergeBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let outcome = crate::helpdesk::merge::merge_tickets(&s.db, tid, ticket_id, body.into).await?;
    Ok(Json(serde_json::json!({
        "survivor": outcome.survivor,
        "survivor_number": outcome.survivor_number,
        "merged": outcome.merged,
        "merged_number": outcome.merged_number,
        "messages_moved": outcome.messages_moved,
    })))
}

/// POST /api/tickets/:id/split — pull one message out into a new ticket.
#[derive(Debug, serde::Deserialize)]
pub struct SplitBody {
    pub message_id: uuid::Uuid,
    pub subject: Option<String>,
    /// Keep the new ticket under this one as its child (audit gap 2.12).
    #[serde(default)]
    pub as_child: bool,
}

pub async fn split_ticket(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(ticket_id): Path<Uuid>,
    Json(body): Json<SplitBody>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let outcome =
        crate::helpdesk::merge::split_message(&s.db, tid, ticket_id, body.message_id, body.subject)
            .await?;
    if body.as_child {
        let mut tx = s.db.begin().await?;
        // A child cannot have children, so a ticket split off a child joins the same parent.
        let parent: Option<Uuid> =
            sqlx::query_scalar("SELECT parent_id FROM tickets WHERE id = $1 AND tenant_id = $2")
                .bind(ticket_id)
                .bind(tid)
                .fetch_optional(&mut *tx)
                .await?
                .flatten();
        super::teamwork::link(
            &mut tx,
            tid,
            outcome.ticket_id,
            Some(parent.unwrap_or(ticket_id)),
        )
        .await?;
        tx.commit().await?;
    }
    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({
            "ticket_id": outcome.ticket_id,
            "number": outcome.number,
            "from_number": outcome.from_number,
            "moved_message": outcome.moved_message,
        })),
    ))
}

/// DELETE /api/tickets/:id
pub async fn delete_ticket(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(ticket_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    // One transaction: the ticket and the bell notices that point at it leave together (2026-12-02).
    // A notice carries the ticket id inside `metadata`, not as a foreign key, so deleting the ticket
    // left an unread entry that opened nothing — measured live: eight such rows in the operator's
    // feed, six of them from torn-down probe tickets. Removing them here keeps a delete honest for
    // a real ticket too, not only a probe's.
    let mut tx = s.db.begin().await?;
    let result = sqlx::query("DELETE FROM tickets WHERE id = $1 AND tenant_id = $2")
        .bind(ticket_id)
        .bind(tid)
        .execute(&mut *tx)
        .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("Ticket not found".into()));
    }

    sqlx::query(
        "DELETE FROM notifications \
          WHERE tenant_id = $1 AND notification_type = 'support_ticket' \
            AND metadata->>'ticket_id' = $2",
    )
    .bind(tid)
    .bind(ticket_id.to_string())
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(Json(json!({ "status": "deleted" })))
}

// ── Messages ─────────────────────────────────────────────────────────────

/// POST /api/tickets/:id/messages
pub async fn add_message(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(ticket_id): Path<Uuid>,
    Json(body): Json<AddMessageRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    // Verify the ticket is reachable by this caller: their own workspace's, or — for a platform admin
    // — a message filed from the public contact page, which belongs to no workspace (2026-11-06).
    // Without the second arm the operator could see such a row in the queue and still answer 404 to
    // their own reply.
    let is_platform = crate::auth::platform_admin::is_platform_admin(&s.db, &c.sub).await?;
    let exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM tickets WHERE id = $1 AND (tenant_id = $2 OR ($3 AND tenant_id IS NULL)))",
    )
    .bind(ticket_id)
    .bind(tid)
    .bind(is_platform)
    .fetch_one(&s.db)
    .await?;

    if !exists {
        return Err(AppError::NotFound("Ticket not found".into()));
    }

    let sender = body.sender_type.unwrap_or_else(|| "agent".to_string());

    // A NOTE IS NOT A REPLY (David, 2026-11-14). The helpdesk's most valuable writing is the kind a
    // customer never sees: "rang them, invoice is already paid", "this is the third time he has asked".
    // Until the database grew a `kind` there was nowhere to put that, and the outbound mail below fired
    // on the AUTHOR — so any attempt at a private note would have been emailed to the customer. The gate
    // is now the kind, and an unknown kind is refused rather than silently treated as a reply.
    let kind = match body.kind.as_deref().map(str::trim) {
        None | Some("") | Some("reply") => "reply",
        Some("note") => "note",
        Some(other) => {
            return Err(AppError::BadRequest(format!(
                "a ticket message is either a reply or a note, not `{other}`"
            )))
        }
    };

    // COLLISION (audit gap 2.11): a teammate is mid-reply. Asked only when the console asks for it.
    if body.check_collision && kind == "reply" {
        if let Ok(me) = Uuid::parse_str(&c.sub) {
            if let Some(warning) =
                crate::presence::replying_now(&s.db, tid, "ticket", ticket_id, me).await?
            {
                return Err(AppError::Conflict(warning));
            }
        }
    }

    let msg = sqlx::query_as::<_, TicketMessage>(
        r#"INSERT INTO ticket_messages (ticket_id, sender_type, message, kind)
           VALUES ($1, $2, $3, $4) RETURNING *"#,
    )
    .bind(ticket_id)
    .bind(&sender)
    .bind(&body.message)
    .bind(kind)
    .fetch_one(&s.db)
    .await?;

    // Touch the ticket, and record the first time a person answered — the first-response clock the
    // SLA work needs. A note does not answer the customer, so it deliberately does not set it.
    sqlx::query(
        "UPDATE tickets
            SET updated_at = NOW(),
                first_responded_at = CASE
                    WHEN $2 = 'reply' AND $3 = 'agent'
                        THEN COALESCE(first_responded_at, NOW())
                    ELSE first_responded_at
                END
          WHERE id = $1",
    )
    .bind(ticket_id)
    .bind(kind)
    .bind(&sender)
    .execute(&s.db)
    .await?;

    // TELL THE ASKER (2026-11-13). The rows above are the thread and the queue; this is the only
    // thing the person who asked actually receives. A public requester (the buyer who pressed
    // "Request this plan", the customer who cannot sign in) has no account and no portal login, so
    // before this the operator's answer existed only inside the console. Best effort by design: the
    // reply is already recorded, so a mail failure is logged and the 201 kept.
    if sender == "agent" && kind == "reply" {
        let row = sqlx::query_as::<_, (String, Option<String>, Option<String>, Option<i32>)>(
            "SELECT subject, contact_email, contact_name, number FROM tickets WHERE id = $1",
        )
        .bind(ticket_id)
        .fetch_optional(&s.db)
        .await;
        match row {
            Ok(Some((subject, Some(email), name, number))) if !email.trim().is_empty() => {
                if let Err(e) = crate::email::send_support_reply_to_requester(
                    &s.db,
                    &email,
                    name.as_deref().unwrap_or(""),
                    &subject,
                    &body.message,
                    number,
                )
                .await
                {
                    tracing::warn!(ticket = %ticket_id, "support reply notice was not sent: {e}");
                }
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(ticket = %ticket_id, error = %e, "could not read the ticket for the reply notice");
            }
        }
    }

    Ok((StatusCode::CREATED, Json(json!(msg))))
}

// ── Quick Stats ───────────────────────────────────────────────────────────

/// GET /api/tickets/stats
pub async fn ticket_stats(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    #[derive(FromRow, Serialize)]
    struct StatRow {
        status: String,
        count: Option<i64>,
    }

    let rows = sqlx::query_as::<_, StatRow>(
        r#"SELECT status, COUNT(*) as count
           FROM tickets WHERE tenant_id = $1 AND source <> 'plan_request' GROUP BY status"#,
    )
    .bind(tid)
    .fetch_all(&s.db)
    .await?;

    let total = rows.iter().fold(0i64, |acc, r| acc + r.count.unwrap_or(0));
    // "NEW" IS A STATUS AND IT HAD NO BUCKET (Giraudy CEO, 2026-11-27). Measured: one ticket with
    // status "new" returned {total:1, open:0, pending:0, resolved:0, closed:0} - the total counted it and
    // no bucket did, so every tile under-read and the sum could never equal the total. It is reported as
    // its own bucket AND inside `open`, because "new" is work nobody has picked up yet; the rule the
    // dashboard needs is total == sum of the parts, so the bucket is named rather than folded away.
    let new_count = rows
        .iter()
        .find(|r| r.status == "new")
        .and_then(|r| r.count)
        .unwrap_or(0);
    let open_only = rows
        .iter()
        .find(|r| r.status == "open")
        .and_then(|r| r.count)
        .unwrap_or(0);
    // NOT folded into open: the CEO's rule is that total == the sum of the buckets, and counting "new" in
    // both places broke exactly that (measured: sum 4 vs total 3). "new" is its own bucket; the convenience
    // number an operator wants is reported separately as `open_including_new`.
    let open = open_only;
    // `in_progress` is NOT a status this table allows (`tickets_status_check`: new, open, pending, on_hold,
    // solved, closed) - measured 2026-11-25, when setting a ticket to in_progress answered 500. The bucket
    // an operator means by "in progress" is `pending`, so report that, and keep the old key pointing at the
    // same number so an existing dashboard tile does not silently read zero.
    let pending = rows
        .iter()
        .find(|r| r.status == "pending")
        .and_then(|r| r.count)
        .unwrap_or(0);
    let in_progress = pending;
    // `resolved` is likewise not in the vocabulary; `solved` is what the table uses.
    let resolved = rows
        .iter()
        .find(|r| r.status == "solved")
        .and_then(|r| r.count)
        .unwrap_or(0);
    let closed = rows
        .iter()
        .find(|r| r.status == "closed")
        .and_then(|r| r.count)
        .unwrap_or(0);

    // ── CUSTOMERS WAITING ON A FIRST REPLY (2026-12-06) ────────────────────────────────────────
    // A ticket is only visible to someone who opens the Tickets screen, and this module's own docs
    // record the cost: a customer email asking to move a booked consultation sat `new` in its
    // workspace for sixteen days. The workspace's bell carries a notice per arrival, but nothing on
    // the FIRST screen says "someone is still waiting". This is that number: unanswered, still in
    // the queue, oldest first. `first_responded_at IS NULL` is the same predicate the "due" view
    // uses, so the card and the work queue can never disagree about who is waiting.
    //
    // One row (the oldest) with a window COUNT(*) — so an empty queue costs no extra query and a
    // busy one still answers in one round trip.
    #[derive(FromRow)]
    struct WaitingRow {
        count: i64,
        oldest_days: i32,
        number: Option<i32>,
        subject: String,
        contact_name: Option<String>,
        contact_email: Option<String>,
    }

    let waiting = sqlx::query_as::<_, WaitingRow>(
        r#"SELECT COUNT(*) OVER () AS count,
                  GREATEST(0, FLOOR(EXTRACT(EPOCH FROM (NOW() - created_at)) / 86400))::int
                      AS oldest_days,
                  number, subject, contact_name, contact_email
             FROM tickets
            WHERE tenant_id = $1
              AND source <> 'plan_request'
              AND first_responded_at IS NULL
              AND status IN ('new', 'open', 'pending', 'on_hold')
            ORDER BY created_at ASC
            LIMIT 1"#,
    )
    .bind(tid)
    .fetch_optional(&s.db)
    .await?;

    let awaiting_reply = match waiting {
        Some(w) => json!({
            "count": w.count,
            "oldest_days": w.oldest_days,
            "oldest_number": w.number,
            "oldest_subject": w.subject,
            "oldest_from": w.contact_name.or(w.contact_email),
        }),
        None => json!({ "count": 0 }),
    };

    Ok(Json(json!({
        "total": total,
        "open": open,
        "new": new_count,
        "open_including_new": open_only + new_count,
        "pending": pending,
        "in_progress": in_progress,
        "resolved": resolved,
        "closed": closed,
        "awaiting_reply": awaiting_reply
    })))
}

// ── Public: the served contact page (no auth, no workspace) ───────────

/// How many messages ONE address may file through the public contact page per hour.
///
/// The arm is anonymous, so without a bound one script could fill the operator's queue. Three is
/// enough for a person writing about a lost password, then a correction.
const PUBLIC_SUPPORT_HOURLY_LIMIT: i64 = 3;

/// Trim and cap a free-text field by CHARACTERS (not bytes): the cap is the client's to exceed and
/// must never split a multi-byte character.
fn cap_chars(raw: &str, max: usize) -> String {
    raw.trim()
        .chars()
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

/// POST /api/public/support-request — a visitor who cannot sign in reaches the team (2026-11-06).
///
/// MEASURED (dns.google and cloudflare-dns.com agree): MX = 0 for this app's domain and every
/// sibling's, and nothing on this host listens on port 25, so every "write to support@…" sentence this
/// app printed sent a customer's message into a bounce — and a locked-out customer, the person who
/// needs help most, had no way to reach anyone.
///
/// This arm files the message into the operator's EXISTING queue: one ticket with no workspace
/// (`tenant_id` NULL, migration 122), the address the visitor typed in `contact_email` (the column this
/// app already answers a form request on), source `form`. A platform admin's ticket queue shows those
/// rows labelled "Website visitor", so the person who can help sees them without a new screen.
///
/// Guards, all refusing BEFORE a row is written: a syntactically real address, a non-empty bounded
/// message, at most three messages from one address per hour (429), and idempotence on an already open
/// ticket with the same address and subject.
pub async fn public_support_request(
    State(s): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(body): Json<super::models::PublicSupportRequest>,
) -> ApiResult<impl IntoResponse> {
    // Optional Turnstile: verified when the caller sends a token. The first-party contact page
    // renders the widget (its hostname, coreswiftcrm.com, covers the app subdomain); a caller that
    // sends no token keeps the door's existing defences (3/hour per address + idempotence), and a
    // token that IS present must verify — fail closed, before any row is written.
    super::form_guard::verify_turnstile(body.turnstile_token.as_deref(), &headers).await?;
    let email = crate::lead_capture::email("Email", &body.email)?;
    // A message pasted out of an email, a spreadsheet or another desk can carry an INVISIBLE NUL
    // byte, which Postgres cannot store in a text column: THIS public door answered
    // `500 {"code":500,"error":true,"message":"Database error"}` with nothing written and no field
    // named (measured live 2026-11-26 on the deployed binary, against
    // `POST /api/public/support-request` — the door behind the $1 Inbox reservation form and the
    // public "contact us" path, so any visitor's paste could lose their request to a 500). The
    // shared hygiene helper strips the NUL; the value's own line breaks survive, so a multi-line
    // message still reads as the visitor typed it.
    // The visitor's name obeys the fleet lead-capture contract too (David, 2026-12-07): bounded at
    // 100 characters and control-character-free, refused with the contract's own sentence. Blank
    // stays allowed — this door does not require a name — but a PRESENT one is never stored unchecked.
    let raw_name = crate::security::free_text::strip_nul(body.name.as_deref().unwrap_or(""));
    let name = if raw_name.trim().is_empty() {
        String::new()
    } else {
        crate::lead_capture::person_name("Name", &raw_name)?
    };
    let message = cap_chars(
        &crate::security::free_text::strip_nul(
            body.body
                .as_deref()
                .or(body.message.as_deref())
                .unwrap_or(""),
        ),
        4000,
    );
    if message.is_empty() {
        return Err(AppError::Validation(
            "Write your message so the team knows what you need.".into(),
        ));
    }
    let subject = cap_chars(&crate::security::free_text::strip_nul(&body.subject), 200);
    if subject.is_empty() {
        return Err(AppError::Validation(
            "Give your message a short subject so the team knows what it is about.".into(),
        ));
    }

    let recent: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM tickets \
          WHERE tenant_id IS NULL AND lower(contact_email) = $1 \
            AND created_at > now() - interval '1 hour'",
    )
    .bind(&email)
    .fetch_one(&s.db)
    .await?;
    if recent >= PUBLIC_SUPPORT_HOURLY_LIMIT {
        return Ok((
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "status": 429,
                "error": "You have sent us several messages in the last hour. Please wait a little, or reply to the email we already have from you.",
                "retry_after_seconds": 3600
            })),
        ));
    }

    // A second identical message is not a second request: the form stays pressable after a send, so a
    // visitor who pressed twice must not mint a twin the operator has to work twice.
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tickets \
          WHERE tenant_id IS NULL AND lower(contact_email) = $1 \
            AND lower(subject) = lower($2) AND status IN ('open','pending') \
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(&email)
    .bind(&subject)
    .fetch_optional(&s.db)
    .await?;
    if let Some(id) = existing {
        return Ok((
            StatusCode::OK,
            Json(json!({
                "status": "existing",
                "ticket_id": id,
                "message": "We already have your message with that subject — the team will reply to the address you gave."
            })),
        ));
    }

    // `source = 'form'` is the value the schema's own check constraint allows for a form submission;
    // the no-workspace marker is `tenant_id IS NULL`, which is what the queue labels on.
    let ticket_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tickets (tenant_id, subject, description, status, priority, source, contact_email, contact_name)
           VALUES (NULL, $1, $2, 'open', 'medium', 'form', $3, $4)
           RETURNING id"#,
    )
    .bind(&subject)
    .bind(&message)
    .bind(&email)
    .bind(if name.is_empty() { None } else { Some(name.as_str()) })
    .fetch_one(&s.db)
    .await?;

    // TELL THE OPERATOR (2026-11-09). The row above is the record the queue reads; this is the
    // notification that makes anyone read it. Until it existed a locked-out customer's only way back
    // in was a console nobody had been told to open. Best effort by design: the ticket is already
    // written, so a mail failure is logged and the 201 kept (never lose a filed request to a mailer).
    // WHAT THE CUSTOMER IS TOLD MUST MATCH WHAT HAPPENED (2026-11-25). This route answered one
    // sentence whether the operator alert went out or was withheld, and the plan-request screen built
    // its confirmation on that sentence: "CoreSwift has been notified … and will email you". Under the
    // mail stop, and for a request filed from the operator's own workspace, nothing was mailed at all —
    // so the screen promised an inbox that was never going to receive anything. The ticket row is the
    // record in every outcome (it stays in the queue), which is why the answer now says which of the two
    // happened and leaves the promise to the branch that can keep it.
    let (notified, notified_reason) = match crate::email::send_support_request_operator_alert(
        &s.db, &name, &email, &subject, &message,
    )
    .await
    {
        Ok(crate::email::SupportAlert::Sent) => (true, None),
        Ok(crate::email::SupportAlert::Withheld(reason)) => {
            tracing::info!(
                ticket = %ticket_id,
                reason,
                "operator alert withheld; the queue row still stands"
            );
            (false, Some(reason.to_string()))
        }
        Err(e) => {
            tracing::warn!(
                ticket = %ticket_id,
                "public support request operator alert was not sent: {e}"
            );
            (
                false,
                Some("no notification email could be sent for this request".to_string()),
            )
        }
    };

    let mut body = json!({
        "status": "open",
        "ticket_id": ticket_id,
        "notified": notified,
        // The queue sentence is true under every outcome; only the first sentence may promise a reply.
        "message": if notified {
            "Your message is with our team. We will reply to the address you gave."
        } else {
            "Your message is in our queue — the team reads it there. No notification email could be sent for this request."
        }
    });
    if let Some(reason) = notified_reason {
        body["notified_reason"] = json!(reason);
    }
    Ok((StatusCode::CREATED, Json(body)))
}

/// File the tier a visitor picked on the price list, at the moment their account is minted
/// (kanban t_71a3a39f).
///
/// WHY IT IS NOW WORKSPACE-SCOPED (2026-12-03, measured on a fresh signup): this row used to be
/// written with `tenant_id = NULL` because the operator's generic ticket list reads
/// `tenant_id = own OR tenant_id IS NULL`. That choice cost the two things the row exists for.
/// A visitor who picked Professional on the price list and created the account got a Free
/// workspace, and (a) their own Billing screen reads `GET /api/v1/plan-requests`, which is scoped
/// on `tenant_id`, so it answered `count: 0` — the ask the signup had just filed was invisible to
/// the person who made it, and (b) the operator's queue saw a row with no workspace, so its only
/// action was "mint a workspace" — which would mint a SECOND workspace for a customer who had just
/// made one. The row therefore carries the workspace the signup minted, and is filed by the same
/// expression the signed-in door uses (one row, one queue, one meaning).
///
/// A PLAN REQUEST IS NOT A SUPPORT CONVERSATION: with the workspace set, the row would otherwise
/// appear in `list_tickets`, in the help-desk stats and in the ticket ceiling, so those reads
/// exclude `source = 'plan_request'`. The plan-request queue (`plan_requests::LIST_SQL`/`OWN_SQL`)
/// is the only reader of these rows, and it always has been.
///
/// Nothing is charged and no plan changes here. An unknown slug, `free` or a zero-price row files
/// NOTHING and says so in the log: the account is already real, so a bad slug must never turn a
/// finished signup into an error page.
///
/// A REAL priced plan may be requested even when it is not on sale yet — the same rule the
/// SIGNED-IN door applies (`POST /api/v1/plan-requests`: *"A plan may be REQUESTED even when it is not
/// on sale yet … what a request must name is a REAL plan with a price"*). Until 2026-11-30 this door
/// also required `is_active`, so a visitor who came from the $1 Inbox page to `/login?plan=inbox` had
/// their pick dropped: the register response carried `plan_request: null`, no row reached the
/// operator's plan-request queue, and the only trace was a generic support ticket the PAGE filed
/// itself when it saw the null (measured: `plan_slug=inbox` → null, `plan_slug=starter` → filed).
/// Selling and requesting are different questions: `is_active` governs the catalogue and the
/// checkout, never the demand queue. The row names the plan plus a waiting-list sentence, so the
/// operator reads a request for a plan that has no payment page yet and nothing can be charged.
pub async fn file_signup_plan_request(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    email: &str,
    name: &str,
    raw_slug: &str,
    raw_cycle: Option<&str>,
) -> Result<Option<serde_json::Value>, AppError> {
    let slug = raw_slug.trim().to_lowercase();
    if slug.is_empty() || slug == "free" {
        return Ok(None);
    }
    // THE INTERVAL IS DATA TOO (2026-12-06). The price list prints "or $1,490 a year" on every paid
    // card; before this, the word never survived sign-up, so every request the operator seated was
    // monthly no matter which price the buyer had pressed — the same defect `plan_slug` closed one
    // field up. An unrecognised word is NOT folded into a guess: the row is still filed (the account
    // is already real) with NO interval, exactly as before this argument existed, and the log names
    // the word so nobody has to guess later.
    let cycle: Option<&'static str> = match raw_cycle.map(str::trim).filter(|c| !c.is_empty()) {
        Some(raw) => match crate::plan_requests::normalise_billing_cycle(Some(raw)) {
            Some(c) => Some(c),
            None => {
                tracing::warn!(
                    cycle = %raw,
                    "signup carried an interval this door does not recognise — the request is filed without one"
                );
                None
            }
        },
        None => None,
    };
    let plan: Option<(String, String, bool, Option<f64>, Option<f64>)> = sqlx::query_as(
        "SELECT slug, name, COALESCE(is_active, true), price_monthly::float8, price_yearly::float8 \
           FROM plans WHERE slug = $1 AND COALESCE(price_monthly, 0) > 0",
    )
    .bind(&slug)
    .fetch_optional(db)
    .await?;
    let Some((plan_slug, plan_name, on_sale, price_monthly, price_yearly)) = plan else {
        tracing::warn!(
            plan = %slug,
            "signup named a plan this installation does not price — no plan request filed"
        );
        return Ok(None);
    };
    let requested_price = match cycle {
        Some("yearly") => price_yearly,
        Some(_) => price_monthly,
        None => None,
    };

    let subject = format!("Plan request at signup: {plan_name} plan");
    let mut message = format!(
        "This workspace picked the {plan_name} plan on the price list and then created the account. \
         Self-serve checkout is not open on this installation, so the switch has to be made by the \
         CoreSwift team. Nothing was charged.\n\nPlan: {plan_name} ({plan_slug})\n\
         Signed up as: {email}"
    );
    // The price line makes the operator's seat step unambiguous: `PUT /api/admin/tenants/:id/plan`
    // takes the interval, and a request that does not name one is how a yearly buyer gets seated
    // monthly. Written from the PLAN ROW, never from anything the request supplied.
    let price_line = match (cycle, requested_price) {
        (Some("yearly"), Some(p)) => Some(format!("Billing interval: yearly — ${p:.2} a year")),
        (Some(_), Some(p)) => Some(format!("Billing interval: monthly — ${p:.2} a month")),
        (Some(c), None) => Some(format!("Billing interval: {c}")),
        (None, _) => None,
    };
    if let Some(line) = price_line {
        message.push('\n');
        message.push_str(&line);
    }
    if !on_sale {
        message.push_str(
            "\n\nThe plan is not on sale yet: this is a waiting-list ask. There is no payment page \
             for it, so nothing can be charged until the team publishes one.",
        );
    }
    // Idempotent on (address, subject, still open) — the same dedupe the public form uses. A dropped
    // connection on the signup page is retried by real people, and a second ask for the same tier is
    // noise the operator has to work twice.
    // A PLAN REQUEST IS IDENTIFIABLE BY DATA (kanban t_42872c18, migration 225). This row used to be
    // written with `source = 'form'` — the value the public contact form writes — leaving the subject
    // sentence as the only marker, so the operator's queue could find it only by matching prose and
    // nothing recorded WHICH plan was asked for. `source = 'plan_request'` plus `plan_slug` is the
    // same pair the signed-in door (POST /api/v1/plan-requests) writes, so both land in ONE queue.
    let filed: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO tickets
               (tenant_id, subject, description, status, priority, source, plan_slug,
                contact_email, contact_name, requested_billing_cycle)
           SELECT $6, $1, $2, 'open', 'medium', 'plan_request', $5, $3, $4, $7
            WHERE NOT EXISTS (
                SELECT 1 FROM tickets
                 WHERE tenant_id = $6 AND source = 'plan_request' AND plan_slug = $5
                   AND status IN ('open','pending'))
           RETURNING id"#,
    )
    .bind(&subject)
    .bind(&message)
    .bind(email)
    .bind(if name.trim().is_empty() {
        None
    } else {
        Some(name.trim())
    })
    .bind(&plan_slug)
    .bind(tenant_id)
    .bind(cycle)
    .fetch_optional(db)
    .await?;

    let Some(ticket_id) = filed else {
        tracing::info!(
            plan = %plan_slug,
            address = %email,
            "signup plan request already on the queue — not filed twice"
        );
        // The INTERVAL is the buyer's latest press, exactly as the signed-in door treats a second
        // ask: one row per plan, but the interval on it is the one they pressed last. Without this a
        // retry that named yearly would leave the operator reading monthly.
        if cycle.is_some() {
            let already: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM tickets \
                  WHERE tenant_id = $1 AND source = 'plan_request' AND plan_slug = $2 \
                    AND status IN ('open','pending') \
                  ORDER BY created_at DESC LIMIT 1",
            )
            .bind(tenant_id)
            .bind(&plan_slug)
            .fetch_optional(db)
            .await?;
            if let Some(id) = already {
                sqlx::query(
                    "UPDATE tickets SET requested_billing_cycle = $2, description = $3, \
                            updated_at = NOW() WHERE id = $1",
                )
                .bind(id)
                .bind(cycle)
                .bind(&message)
                .execute(db)
                .await?;
            }
        }
        return Ok(Some(json!({
            "plan_slug": plan_slug,
            "plan_name": plan_name,
            "billing_cycle": cycle,
            "requested_price": requested_price,
            "status": "existing"
        })));
    };

    // Tell the OPERATOR, through the one implementation the contact page uses (best effort: the row
    // above is the record, so a mail failure must never undo a finished signup). A synthetic address
    // (a proof run) is withheld by that function itself, before any mail is queued.
    if let Err(e) =
        crate::email::send_support_request_operator_alert(db, name, email, &subject, &message).await
    {
        tracing::warn!(
            ticket = %ticket_id,
            "signup plan-request operator alert was not sent: {e}"
        );
    }

    Ok(Some(json!({
        "plan_slug": plan_slug,
        "plan_name": plan_name,
        "billing_cycle": cycle,
        "requested_price": requested_price,
        "ticket_id": ticket_id,
        "status": "filed"
    })))
}

/// POST /api/public/plan-request — a visitor who is NOT signed in asks for a priced plan.
///
/// WHY THIS DOOR EXISTS (2026-11-30, kanban t_2df7f335's page side): the served $1 Inbox page
/// (`coreswiftcrm.com/inbox`) filed its reservation through `POST /api/public/support-request`, i.e.
/// `source = 'form'` with the plan named only in prose. The operator's plan-request queue reads
/// `source = 'plan_request'` and `plan_slug`, so demand for a plan that is not on sale yet was
/// invisible AS DEMAND — and that count is exactly what decides when `plans.is_active` is flipped.
/// This arm writes the same row shape the signed-in door (`POST /api/v1/plan-requests`) and the
/// signup arm write: one queue, one meaning, whether the person asking has an account or not.
///
/// Guards, all refusing BEFORE a row is written: a syntactically real address, a slug naming a REAL
/// priced plan (unknown / `free` / zero-price refused 400 — nothing filed), at most three asks from
/// one address per hour (429), and idempotence on the same address + plan + still-open row.
pub async fn public_plan_request(
    State(s): State<AppState>,
    Json(body): Json<super::models::PublicPlanRequest>,
) -> ApiResult<impl IntoResponse> {
    let email = crate::lead_capture::email("Email", &body.email)?;
    // The visitor's name obeys the fleet lead-capture contract too (David, 2026-12-07): bounded at
    // 100 characters and control-character-free, refused with the contract's own sentence. Blank
    // stays allowed — this door does not require a name — but a PRESENT one is never stored unchecked.
    let raw_name = crate::security::free_text::strip_nul(body.name.as_deref().unwrap_or(""));
    let name = if raw_name.trim().is_empty() {
        String::new()
    } else {
        crate::lead_capture::person_name("Name", &raw_name)?
    };
    let note = cap_chars(
        &crate::security::free_text::strip_nul(
            body.note
                .as_deref()
                .or(body.message.as_deref())
                .unwrap_or(""),
        ),
        2000,
    );
    let slug = body.plan_slug.trim().to_lowercase();
    if slug.is_empty() || slug == "free" {
        return Err(AppError::Validation(
            "Name the plan you want so the team knows which one to set up.".into(),
        ));
    }
    // A plan may be REQUESTED even when it is not on sale yet — `is_active` governs the catalogue
    // and the checkout, never the demand queue. What a request must name is a REAL plan with a price.
    let plan: Option<(String, String, bool)> = sqlx::query_as(
        "SELECT slug, name, COALESCE(is_active, true) FROM plans \
          WHERE slug = $1 AND COALESCE(price_monthly, 0) > 0",
    )
    .bind(&slug)
    .fetch_optional(&s.db)
    .await?;
    let Some((plan_slug, plan_name, on_sale)) = plan else {
        return Err(AppError::Validation(
            "That is not a plan this installation prices — nothing was filed.".into(),
        ));
    };

    let recent: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM tickets \
          WHERE tenant_id IS NULL AND lower(contact_email) = $1 \
            AND created_at > now() - interval '1 hour'",
    )
    .bind(&email)
    .fetch_one(&s.db)
    .await?;
    if recent >= PUBLIC_SUPPORT_HOURLY_LIMIT {
        return Ok((
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "status": 429,
                "error": "You have sent us several messages in the last hour. Please wait a little, or reply to the email we already have from you.",
                "retry_after_seconds": 3600
            })),
        ));
    }

    let subject = format!("Plan request from the website: {plan_name} plan");
    let mut message = format!(
        "This visitor asked for the {plan_name} plan from the website and is not signed in. \
         Nothing was charged.\n\nPlan: {plan_name} ({plan_slug})"
    );
    if !on_sale {
        message.push_str(
            "\n\nThe plan is not on sale yet: this is a waiting-list ask. There is no payment page \
             for it, so nothing can be charged until the team publishes one.",
        );
    }
    if !note.is_empty() {
        message.push_str(&format!("\n\nThey wrote:\n{note}"));
    }

    let filed: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO tickets
               (tenant_id, subject, description, status, priority, source, plan_slug,
                contact_email, contact_name)
           SELECT NULL, $1, $2, 'open', 'medium', 'plan_request', $5, $3, $4
            WHERE NOT EXISTS (
                SELECT 1 FROM tickets
                 WHERE tenant_id IS NULL AND lower(contact_email) = lower($3)
                   AND lower(subject) = lower($1) AND status IN ('open','pending'))
           RETURNING id"#,
    )
    .bind(&subject)
    .bind(&message)
    .bind(&email)
    .bind(if name.is_empty() {
        None
    } else {
        Some(name.as_str())
    })
    .bind(&plan_slug)
    .fetch_optional(&s.db)
    .await?;

    let Some(ticket_id) = filed else {
        return Ok((
            StatusCode::OK,
            Json(json!({
                "status": "existing",
                "plan_slug": plan_slug,
                "plan_name": plan_name,
                "message": "You already asked for this plan — the team has your request."
            })),
        ));
    };

    // Tell the OPERATOR through the one implementation every public form uses (best effort: the row
    // above is the record). A synthetic address is withheld inside that function, before any send.
    let (notified, notified_reason) = match crate::email::send_support_request_operator_alert(
        &s.db, &name, &email, &subject, &message,
    )
    .await
    {
        Ok(crate::email::SupportAlert::Sent) => (true, None),
        Ok(crate::email::SupportAlert::Withheld(reason)) => {
            tracing::info!(
                ticket = %ticket_id,
                reason,
                "operator alert withheld; the plan-request row still stands"
            );
            (false, Some(reason.to_string()))
        }
        Err(e) => {
            tracing::warn!(
                ticket = %ticket_id,
                "public plan-request operator alert was not sent: {e}"
            );
            (
                false,
                Some("no notification email could be sent for this request".to_string()),
            )
        }
    };

    let mut body = json!({
        "status": "open",
        "ticket_id": ticket_id,
        "plan_slug": plan_slug,
        "plan_name": plan_name,
        "on_sale": on_sale,
        "notified": notified,
        // What the visitor is told must match what happened: only the first sentence promises a mail.
        "message": if notified {
            "Your request is with our team. Nothing was charged."
        } else {
            "Your request is in our queue — the team reads it there. Nothing was charged."
        }
    });
    if let Some(reason) = notified_reason {
        body["notified_reason"] = json!(reason);
    }
    Ok((StatusCode::CREATED, Json(body)))
}

/// POST /api/public/support-answer — the person who wrote from the contact page reads our answer.
///
/// The filing arm above (2026-11-06) writes ONE ticket with no workspace and the address the visitor
/// typed. The operator answers it through the existing queue, which writes the words into
/// `ticket_messages` (`sender_type = 'agent'`) — a thread only a SIGNED-IN caller could load. The
/// person who filed from the contact page is, by definition, the one who cannot sign in, so they
/// hand-wrote their problem and then had no way to read the answer. This route is that way.
///
/// The capability is the pair: the ticket's own uuid (given to the visitor when the form was sent)
/// plus the address they filed with. Both must match the row, and every mismatch — unknown
/// reference, malformed reference, another person's reference — answers the SAME neutral sentence,
/// so the route cannot be used to test whether a reference exists.
pub async fn public_support_answer(
    State(s): State<AppState>,
    Json(body): Json<super::models::PublicSupportAnswer>,
) -> ApiResult<impl IntoResponse> {
    let missing = || {
        AppError::NotFound(
            "We have no message from that address with that reference. Check the reference and the \
             email address you filed with."
                .to_string(),
        )
    };
    let id = Uuid::parse_str(body.ticket_id.trim()).map_err(|_| missing())?;
    // The filing arm stores the address NORMALISED, so the read normalises the same way: a visitor
    // who types `Probe@Example.com ` must find the row filed as `probe@example.com`.
    let email = crate::security::email_addr::normalize(&body.email).map_err(|_| missing())?;

    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT subject, status FROM tickets \
          WHERE id = $1 AND tenant_id IS NULL AND lower(contact_email) = $2",
    )
    .bind(id)
    .bind(&email)
    .fetch_optional(&s.db)
    .await?;
    let Some((subject, status)) = row else {
        return Err(missing());
    };

    let messages: Vec<(String, String, String)> = sqlx::query_as(
        // public_support_answer is reachable with a ticket id and an email address: it is the
        // customer's own view, so an internal note must not be in it.
        "SELECT sender_type, message, created_at::text FROM ticket_messages \
          WHERE ticket_id = $1 AND kind NOT IN ('note', 'event') ORDER BY created_at ASC",
    )
    .bind(id)
    .fetch_all(&s.db)
    .await?;

    // `from` is what the page prints in front of each bubble: our words vs the visitor's own. An
    // empty thread is honest (`answered: false`) rather than an empty green box.
    let answered = messages.iter().any(|(sender, _, _)| sender == "agent");
    let thread: Vec<serde_json::Value> = messages
        .into_iter()
        .map(|(sender, message, at)| {
            json!({
                "from": if sender == "agent" { "us" } else { "you" },
                "message": message,
                "at": at,
            })
        })
        .collect();

    Ok((
        StatusCode::OK,
        Json(json!({
            "id": id.to_string(),
            "subject": subject,
            "status": status,
            "answered": answered,
            "messages": thread,
        })),
    ))
}

// ── Public Contact Form (no auth) ─────────────────────────────────────

/// POST /api/public/contact — creates a ticket without auth
pub async fn public_contact_form(
    State(s): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(body): Json<super::models::ContactFormRequest>,
) -> ApiResult<impl IntoResponse> {
    // ── BOT TRAPS, BEFORE VALIDATION (kanban t_471d05c8) ──────────────────────────────────────
    // A filled honeypot (`website`) or a submit timer (`form_ts`) outside the 3 s .. 2 h window is
    // a machine. It gets the ORDINARY 201 ticket shape and NOTHING is written: a bot learns nothing
    // from the answer, and a refused field would only tell it which trap fired. Timer absent = a
    // legacy embed and passes through.
    if super::form_guard::trap_triggered(
        body.website.as_deref(),
        body.form_ts,
        super::form_guard::now_ms(),
    ) {
        let now = chrono::Utc::now();
        let phantom = super::models::Ticket {
            id: uuid::Uuid::new_v4(),
            tenant_id: Some(body.tenant_id),
            subject: crate::security::free_text::strip_nul(&body.subject),
            description: crate::security::free_text::strip_nul(&body.message),
            status: "open".to_string(),
            priority: body
                .priority
                .clone()
                .unwrap_or_else(|| "medium".to_string()),
            assigned_to: None,
            contact_id: None,
            source: "form".to_string(),
            contact_email: body.email.clone(),
            contact_name: body.name.clone(),
            number: None,
            ai_state: "none".to_string(),
            first_response_due: None,
            resolution_due: None,
            first_responded_at: None,
            solved_at: None,
            created_at: now,
            updated_at: now,
        };
        tracing::info!("public contact form: bot trap fired - answered success, nothing written");
        return Ok((StatusCode::CREATED, Json(json!(phantom))));
    }
    // Optional Turnstile: verified when the caller sends a token (a first-party page can render the
    // widget; a caller that sends none is still governed by trap + timer + the 5/hour IP limit).
    super::form_guard::verify_turnstile(body.turnstile_token.as_deref(), &headers).await?;

    let priority = body.priority.unwrap_or_else(|| "medium".to_string());
    let name = body.name.unwrap_or_else(|| "Website Visitor".to_string());
    let email = body.email.unwrap_or_default();
    // ── THE FLEET LEAD-CAPTURE CONTRACT (David, 2026-12-07) ─────────────────────────────────────
    // A visitor typed their own details into a public form: the email must be an address and the
    // name must be a name, refused with the contract's own sentence as a 422. An empty email stays
    // allowed here (the form treats it as optional) but a PRESENT one is never stored unchecked.
    let email = if email.trim().is_empty() {
        String::new()
    } else {
        crate::lead_capture::email("Email", &email)?
    };
    let name = crate::lead_capture::person_name("Name", &name)?;
    // An unauthenticated door: a message pasted out of a spreadsheet, an email or another desk can
    // carry an INVISIBLE NUL byte, which Postgres cannot store — the INSERT then answered
    // `500 {"code":500,"error":true,"message":"Database error"}` and the visitor's message was lost
    // with no field named (the same class as `/api/public/support-request`, fixed the same day). Only
    // the invisible byte goes; every character a person can see, and every line break, is kept.
    let subject = crate::security::free_text::strip_nul(&body.subject);
    let message = crate::security::free_text::strip_nul(&body.message);
    let name = crate::security::free_text::strip_nul(&name);

    // ── SPAM HOLD (kanban t_471d05c8) ─────────────────────────────────────────────────────────
    // Scored, never dropped: a message that looks like spam is STORED with `spam_held` + the
    // reasons, so a real lead is never lost. The contact form notifies nobody today; the flag is
    // what keeps a future notification or automation pass from treating it as a live request.
    let spam = super::form_guard::spam_reasons(&subject, &message, &email);
    let held = !spam.is_empty();
    let spam_reason = held.then(|| spam.join(","));
    if held {
        tracing::info!(reasons = %spam.join(","), "public contact form: spam-scored submission held");
    }

    let ticket = sqlx::query_as::<_, super::models::Ticket>(
        r#"INSERT INTO tickets (tenant_id, subject, description, status, priority, source, contact_email, contact_name, spam_held, spam_reason)
           VALUES ($1, $2, $3, 'open', $4, 'form', $5, $6, $7, $8)
           RETURNING *"#
    )
    .bind(body.tenant_id)
    .bind(&subject)
    .bind(&message)
    .bind(&priority)
    .bind(&email)
    .bind(&name)
    .bind(held)
    .bind(&spam_reason)
    .fetch_one(&s.db)
    .await?;

    Ok((StatusCode::CREATED, Json(json!(ticket))))
}

// ── Public: Tenant-scoped ticket submit (no auth) ─────────────────────

/// POST /s/:tid/ticket — embedded form submission
pub async fn public_submit_ticket(
    State(s): State<AppState>,
    Path(tenant_id): Path<uuid::Uuid>,
    headers: axum::http::HeaderMap,
    Json(body): Json<super::models::PublicTicketRequest>,
) -> ApiResult<impl IntoResponse> {
    // ── BOT TRAPS, BEFORE VALIDATION (kanban t_471d05c8) ──────────────────────────────────────
    // Same rule as the contact form: a filled honeypot or a submit timer outside 3 s .. 2 h gets the
    // ORDINARY 201 "received" shape with a throwaway id and writes NOTHING. The widget on a
    // customer's site cannot render Turnstile (that host is not on the widget's domain list), so
    // these traps plus the 5/hour IP limit are that door's defence.
    if super::form_guard::trap_triggered(
        body.website.as_deref(),
        body.form_ts,
        super::form_guard::now_ms(),
    ) {
        tracing::info!("ticket widget: bot trap fired - answered success, nothing written");
        return Ok((
            StatusCode::CREATED,
            Json(json!({
                "status": "received",
                "ticket_id": uuid::Uuid::new_v4(),
                "number": null,
            })),
        ));
    }
    // Optional Turnstile: verified when the caller sends a token.
    super::form_guard::verify_turnstile(body.turnstile_token.as_deref(), &headers).await?;

    let priority = body.priority.unwrap_or_else(|| "medium".to_string());
    let name = body.name.unwrap_or_else(|| "Website Visitor".to_string());
    let email = body.email.unwrap_or_default();
    // ── THE FLEET LEAD-CAPTURE CONTRACT (David, 2026-12-07) ─────────────────────────────────────
    // A visitor typed their own details into a public form: the email must be an address and the
    // name must be a name, refused with the contract's own sentence as a 422. An empty email stays
    // allowed here (the form treats it as optional) but a PRESENT one is never stored unchecked.
    let email = if email.trim().is_empty() {
        String::new()
    } else {
        crate::lead_capture::email("Email", &email)?
    };
    let name = crate::lead_capture::person_name("Name", &name)?;
    // The embedded widget's own submit arm — also unauthenticated, also a text column: the same
    // invisible NUL byte 500'd it (`Database error`, nothing written). Stripped here; visible
    // characters and line breaks are kept as the visitor typed them.
    let subject = crate::security::free_text::strip_nul(&body.subject);
    let message = crate::security::free_text::strip_nul(&body.message);
    let name = crate::security::free_text::strip_nul(&name);

    // ── SPAM HOLD (kanban t_471d05c8) ─────────────────────────────────────────────────────────
    // Scored content (>=2 links, throwaway domain, repeated text). A held ticket is STORED with
    // `spam_held` + the reasons so a real lead is never lost, but it is NOT notified and NOT routed:
    // `routed_at` is stamped on insert so the routing worker's `routed_at IS NULL` work list never
    // picks it up (which is also what would fire routing-based automation), and the account notice
    // below is skipped.
    let spam = super::form_guard::spam_reasons(&subject, &message, &email);
    let held = !spam.is_empty();
    let spam_reason = held.then(|| spam.join(","));
    if held {
        tracing::info!(reasons = %spam.join(","), "ticket widget: spam-scored submission held (not notified, not routed)");
    }

    let mut tx = s.db.begin().await?;
    let ticket = sqlx::query_as::<_, super::models::Ticket>(
        r#"INSERT INTO tickets (tenant_id, subject, description, status, priority, source, contact_email, contact_name, spam_held, spam_reason, routed_at)
           VALUES ($1, $2, $3, 'open', $4, 'form', $5, $6, $7, $8, CASE WHEN $7 THEN now() ELSE NULL END)
           RETURNING *"#
    )
    .bind(tenant_id)
    .bind(&subject)
    .bind(&message)
    .bind(&priority)
    .bind(&email)
    .bind(&name)
    .bind(held)
    .bind(&spam_reason)
    .fetch_one(&mut *tx)
    .await?;

    // The visitor's request must reach the people who work this queue (`helpdesk::notify`,
    // 2026-12-30's fan-out covered inbound MAIL only, so every request filed at this public door —
    // the conversational widget on the customer's own site — landed silently). Same transaction as
    // the ticket: the row and its notice commit together, and a notice failure is logged rather
    // than losing the visitor's message. A HELD ticket skips the notice entirely (t_471d05c8).
    let notice_from = if email.trim().is_empty() {
        &name
    } else {
        &email
    };
    if !held {
        if let Err(e) = crate::helpdesk::notify::notify_ticket_activity(
            &mut *tx,
            tenant_id,
            ticket.id,
            crate::helpdesk::notify::TicketNotice::Opened {
                number: ticket.number.unwrap_or_default(),
                subject: &subject,
                from: notice_from,
                door: crate::helpdesk::notify::TicketDoor::WebsiteForm,
            },
        )
        .await
        {
            tracing::warn!(
                ticket = %ticket.id,
                error = %e,
                "website request filed, but the account notice was not written"
            );
        }
    }
    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "status": "received",
            "ticket_id": ticket.id,
            // the widget tells the visitor this, so they have something to quote in a reply
            "number": ticket.number,
        })),
    ))
}
pub async fn support_embed_script(
    State(_s): State<AppState>,
    Path(tenant_id): Path<uuid::Uuid>,
) -> impl IntoResponse {
    // A CONVERSATION, NOT A FORM (David, 2026-11-14). The widget used to open with three fields and a Send
    // button, which asks a stranger to do the work before they have been helped. It now opens with a greeting
    // and a message box: the visitor says what is wrong, we answer from the published articles if we can, and
    // the form appears only when a person is actually needed — with the whole conversation attached, so the
    // agent reads what was said instead of a single flattened line.
    let js = format!(
        r#"(function(){{
  var d=document;
  if(d.getElementById('crm-support-root'))return;
  var tid='{tid}';
  // The widget is served by whichever host the customer embedded it from, so the API base comes from this
  // script's own URL rather than a hardcoded host.
  var me=d.currentScript;
  var BASE=(me&&me.src?me.src:'').replace(/\/s\/[^\/]+\/widget\.js.*$/,'')||'https://coreswiftcrm.com';

  var S={{said:[], first:'', stage:'chat', answered:false, form_ts:0}};

  var s=d.createElement('style');
  s.textContent='.csb-fab{{position:fixed;bottom:20px;right:20px;z-index:9999;display:flex;align-items:center;gap:8px;background:#0ea5e9;color:#fff;border:none;border-radius:50px;padding:14px 22px;font:600 15px -apple-system,system-ui,sans-serif;cursor:pointer;box-shadow:0 4px 20px rgba(14,165,233,.35)}}' +
    '.csb-fab:hover{{transform:scale(1.04)}}' +
    '.csb-fab-ico{{font-size:17px}}' +
    '.csb-panel{{position:fixed;bottom:88px;right:20px;z-index:9998;width:378px;max-width:calc(100vw - 32px);height:520px;max-height:calc(100vh - 120px);background:#fff;border-radius:16px;box-shadow:0 12px 44px rgba(15,23,42,.18);display:none;overflow:hidden;font:14px/1.5 -apple-system,system-ui,sans-serif;color:#0f172a}}' +
    '.csb-panel.on{{display:flex;flex-direction:column}}' +
    '.csb-head{{background:#0ea5e9;color:#fff;padding:14px 16px;display:flex;align-items:center;justify-content:space-between;flex:0 0 auto}}' +
    '.csb-title{{font-weight:600;font-size:15px}}' +
    '.csb-x{{background:none;border:none;color:#fff;font-size:22px;line-height:1;cursor:pointer;padding:0 4px}}' +
    '.csb-log{{flex:1 1 auto;overflow-y:auto;padding:14px;background:#f8fafc}}' +
    '.csb-b{{max-width:86%;padding:9px 12px;border-radius:14px;margin-bottom:9px;white-space:pre-wrap;word-wrap:break-word}}' +
    '.csb-you{{margin-left:auto;background:#0ea5e9;color:#fff;border-bottom-right-radius:4px}}' +
    '.csb-us{{background:#fff;border:1px solid #e2e8f0;border-bottom-left-radius:4px}}' +
    '.csb-art{{display:block;width:100%;text-align:left;background:#fff;border:1px solid #bae6fd;color:#0369a1;border-radius:10px;padding:8px 10px;margin:0 0 7px;font:inherit;cursor:pointer}}' +
    '.csb-art:hover{{background:#f0f9ff}}' +
    '.csb-chip{{display:inline-block;background:#fff;border:1px solid #cbd5e1;border-radius:20px;padding:7px 13px;margin:0 6px 8px 0;font:inherit;cursor:pointer;color:#0f172a}}' +
    '.csb-chip:hover{{border-color:#0ea5e9;color:#0369a1}}' +
    '.csb-form{{flex:0 0 auto;padding:0 14px;background:#f8fafc}}' +
    '.csb-form input{{width:100%;box-sizing:border-box;padding:9px 11px;margin-bottom:7px;border:1px solid #e2e8f0;border-radius:9px;font:inherit;outline:none}}' +
    '.csb-form input:focus{{border-color:#0ea5e9;box-shadow:0 0 0 3px rgba(14,165,233,.15)}}' +
    '.csb-go{{width:100%;background:#0ea5e9;color:#fff;border:none;border-radius:9px;padding:11px;font:600 14px inherit;cursor:pointer;margin-bottom:10px}}' +
    '.csb-go:disabled{{opacity:.6;cursor:default}}' +
    '.csb-row{{flex:0 0 auto;display:flex;gap:8px;padding:10px 14px 14px;border-top:1px solid #e2e8f0;background:#fff}}' +
    '.csb-in{{flex:1 1 auto;padding:10px 12px;border:1px solid #e2e8f0;border-radius:10px;font:inherit;outline:none;min-width:0}}' +
    '.csb-in:focus{{border-color:#0ea5e9;box-shadow:0 0 0 3px rgba(14,165,233,.15)}}' +
    '.csb-send{{background:#0ea5e9;color:#fff;border:none;border-radius:10px;padding:0 16px;font:600 14px inherit;cursor:pointer}}' +
    '.csb-send:disabled{{opacity:.6;cursor:default}}' +
    '.csb-note{{font-size:11px;color:#64748b;padding:0 2px 8px}}';
  d.head.appendChild(s);

  var fab=d.createElement('button');
  fab.type='button'; fab.className='csb-fab'; fab.setAttribute('aria-label','Open support chat');
  fab.innerHTML='<span class="csb-fab-ico">💬</span><span>Support</span>';
  d.body.appendChild(fab);

  var p=d.createElement('div');
  p.id='crm-support-root'; p.className='csb-panel'; p.setAttribute('role','dialog');
  p.setAttribute('aria-label','Support');
  p.innerHTML='<div class="csb-head"><div class="csb-title">Support</div>' +
    '<button class="csb-x" type="button" aria-label="Close support">×</button></div>' +
    '<div class="csb-log" id="csb-log" role="log" aria-live="polite"></div>' +
    '<div class="csb-form" id="csb-form"></div>' +
    '<div class="csb-row"><input class="csb-in" id="csb-in" placeholder="Write a message…" autocomplete="off" aria-label="Your message">' +
    '<button class="csb-send" id="csb-send" type="button">Send</button></div>';
  d.body.appendChild(p);

  var log=p.querySelector('#csb-log'), input=p.querySelector('#csb-in'),
      sendBtn=p.querySelector('#csb-send'), formSlot=p.querySelector('#csb-form');

  function esc(v){{return String(v==null?'':v).replace(/[&<>"']/g,function(c){{
    return {{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}}[c]}})}}

  function scroll(){{log.scrollTop=log.scrollHeight}}

  function bubble(who,text){{
    var el=d.createElement('div');
    el.className='csb-b '+(who==='you'?'csb-you':'csb-us');
    el.textContent=text;
    log.appendChild(el); scroll();
    if(who==='you'){{S.said.push(text)}}
    return el;
  }}

  function toggle(){{
    var open=p.classList.toggle('on');
    fab.style.display=open?'none':'flex';
    if(open){{
      if(!log.childNodes.length){{
        bubble('us','Hi 👋 What can we help you with today?');
      }}
      input.focus();
    }}
  }}

  fab.onclick=toggle;
  p.querySelector('.csb-x').onclick=toggle;

  // ── searching what we already know ─────────────────────────────────────────────────────
  function search(text){{
    fetch(BASE+'/api/public/helpdesk/kb?w='+encodeURIComponent(tid)+'&q='+encodeURIComponent(text))
      .then(function(r){{return r.json()}})
      .then(function(res){{
        var list=(res&&res.articles)||[];
        if(!list.length){{ offerHuman('I could not find an answer for that.'); return }}
        var el=bubble('us','A couple of answers that might help before a person does:');
        list.slice(0,3).forEach(function(a){{
          var b=d.createElement('button');
          b.type='button'; b.className='csb-art'; b.textContent=a.title;
          b.onclick=function(){{
            var body=d.createElement('div');
            body.className='csb-b csb-us';
            body.innerHTML='<strong>'+esc(a.title)+'</strong><div style="margin-top:6px">'+
              esc(a.body_md).replace(/\n/g,'<br>')+'</div>';
            log.appendChild(body); scroll();
          }};
          log.appendChild(b);
        }});
        scroll();
        chip('That answered it — thanks', function(){{ bubble('us','Glad it helped. If anything else comes up, just write here.'); }});
        chip('Talk to a person', function(){{ offerHuman('Of course.'); }});
      }})
      .catch(function(){{ offerHuman('') }});
  }}

  function chip(label,fn){{
    var b=d.createElement('button');
    b.type='button'; b.className='csb-chip'; b.textContent=label; b.onclick=fn;
    log.appendChild(b); scroll();
  }}

  // ── asking for a person ────────────────────────────────────────────────────────────────
  function offerHuman(prefix){{
    if(S.stage==='human')return;
    S.stage='human';
    // Bot traps (kanban t_471d05c8): the clock starts when the form APPEARS, and a hidden field a
    // human never sees rides along. The widget on a customer's site cannot render Turnstile (that
    // host is not on the widget's domain list), so this door relies on trap + timer + the 5/hour IP
    // limit on the server.
    S.form_ts=Date.now();
    if(prefix){{ bubble('us', prefix + ' Leave your name and email and a person will reply by email.'); }}
    else {{ bubble('us','Leave your name and email and a person will reply by email.'); }}
    var trap=d.createElement('input'); trap.type='text'; trap.id='csb-website'; trap.name='website';
    trap.tabIndex=-1; trap.setAttribute('autocomplete','off'); trap.setAttribute('aria-hidden','true');
    trap.style.cssText='position:absolute;left:-9999px;top:-9999px;width:1px;height:1px;opacity:0;pointer-events:none';
    var name=d.createElement('input'); name.id='csb-name'; name.placeholder='Your name';
    name.setAttribute('aria-label','Your name');
    var mail=d.createElement('input'); mail.id='csb-email'; mail.type='email';
    mail.placeholder='you@example.com'; mail.setAttribute('aria-label','Your email');
    var go=d.createElement('button'); go.type='button'; go.className='csb-go'; go.textContent='Send to a person';
    go.onclick=function(){{ submit(name.value, mail.value, go) }};
    formSlot.innerHTML='';
    formSlot.appendChild(trap); formSlot.appendChild(name); formSlot.appendChild(mail); formSlot.appendChild(go);
    name.focus();
  }}

  function transcript(){{
    if(!S.said.length) return '(the visitor sent no messages)';
    return 'Conversation from the website widget:\n\n' +
      S.said.map(function(t){{return '- ' + t}}).join('\n');
  }}

  function submit(name, email, btn){{
    if(!email || email.indexOf('@')<1){{ alert('Please add an email address so we can reply.'); return }}
    btn.disabled=true; btn.textContent='Sending…';
    fetch(BASE+'/s/'+tid+'/ticket',{{
      method:'POST', headers:{{'Content-Type':'application/json'}},
      body:JSON.stringify({{
        subject:(S.first||'Support request').slice(0,110),
        message:transcript(),
        name:name||'Website Visitor',
        email:email,
        priority:'medium',
        website:((d.getElementById('csb-website')||{{}}).value||''),
        form_ts:S.form_ts
      }})
    }})
      .then(function(r){{return r.json().then(function(j){{if(!r.ok){{throw new Error((j&&j.message)||'Please try again in a moment.')}}return j}})}})
      .then(function(res){{
        formSlot.innerHTML='';
        S.stage='done';
        var ref=res&&res.number?(' Your reference is CS-'+res.number+'.'):'';
        bubble('us','Thank you — we have it.'+ref+' We will reply to '+email+'.');
        input.disabled=true; sendBtn.disabled=true;
      }})
      .catch(function(e){{ btn.disabled=false; btn.textContent='Send to a person';
        alert('That did not send: '+e.message) }});
  }}

  // ── sending a message ──────────────────────────────────────────────────────────────────
  function say(){{
    var text=(input.value||'').trim();
    if(!text)return;
    input.value='';
    if(!S.first)S.first=text;
    bubble('you', text);
    if(S.stage==='chat'||S.stage==='human'){{
      // one search per message: the visitor's own words are the query, no tagging needed
      if(S.stage==='chat') search(text);
    }}
  }}

  sendBtn.onclick=say;
  input.addEventListener('keydown', function(e){{
    if(e.key==='Enter' && !e.shiftKey){{ e.preventDefault(); say() }}
  }});
}})();"#,
        tid = tenant_id
    );

    (
        StatusCode::OK,
        [(axum::http::header::CONTENT_TYPE, "application/javascript")],
        js,
    )
}
