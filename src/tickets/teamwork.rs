//! PARENT AND CHILD TICKETS, SCENARIOS AND THE ROUTING SCREEN (audit gap 2.12).
//!
//! * A ticket can be split into children or linked under a parent. One level only: a child cannot have
//!   children, so "what is this waiting on?" always has one short answer.
//! * Closing a parent with open children is a question, never a guess: without an answer
//!   (`children: "close" | "leave"`) the update is refused and nothing changes.
//! * A scenario is a saved set of ticket actions. It runs in one transaction, so a scenario either
//!   happened or did not. A reply template is handed BACK for the reply box; a scenario never sends.

use axum::{
    extract::{Extension, Path, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::helpdesk::routing::{self, clean, event};
use crate::AppState;

const STATUSES: [&str; 6] = ["new", "open", "pending", "on_hold", "solved", "closed"];
const PRIORITIES: [&str; 4] = ["low", "medium", "high", "urgent"];

fn tenant_of(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}
fn admin_only(c: &Claims) -> Result<(), AppError> {
    if crate::auth::middleware::is_account_admin(&c.role) {
        return Ok(());
    }
    Err(AppError::ForbiddenReason(
        "Only an account administrator can change this.".into(),
    ))
}
/// The ticket is this account's, and this person may work on it (the same rule `get_ticket` applies).
async fn mine(db: &PgPool, c: &Claims, ticket: Uuid) -> Result<Uuid, AppError> {
    let tenant = tenant_of(c)?;
    let ok: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM tickets t WHERE t.id = $1 AND t.tenant_id = $2
            AND ($3 OR t.assigned_to = $4 OR EXISTS (SELECT 1 FROM private_email_messages m
                 WHERE m.ticket_id = t.id AND m.assigned_user_id = $4)))",
    )
    .bind(ticket)
    .bind(tenant)
    .bind(crate::auth::middleware::is_account_admin(&c.role))
    .bind(Uuid::parse_str(&c.sub).ok())
    .fetch_one(db)
    .await?;
    if ok {
        Ok(tenant)
    } else {
        Err(AppError::NotFound("Ticket not found".into()))
    }
}

// ── parent and children ──────────────────────────────────────────────────────────────────────

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Relative {
    pub id: Uuid,
    pub number: Option<i32>,
    pub subject: String,
    pub status: String,
    pub priority: String,
    pub assigned_to: Option<Uuid>,
}

/// `{ parent, children, open_children }` for the ticket screen.
pub async fn family(db: &PgPool, tenant: Uuid, ticket: Uuid) -> Result<Value, AppError> {
    let parent: Option<Relative> = sqlx::query_as(
        "SELECT p.id, p.number, p.subject, p.status, p.priority, p.assigned_to
           FROM tickets t JOIN tickets p ON p.id = t.parent_id AND p.tenant_id = $2
          WHERE t.id = $1 AND t.tenant_id = $2",
    )
    .bind(ticket)
    .bind(tenant)
    .fetch_optional(db)
    .await?;
    let children: Vec<Relative> = sqlx::query_as(
        "SELECT id, number, subject, status, priority, assigned_to FROM tickets
          WHERE parent_id = $1 AND tenant_id = $2 ORDER BY number",
    )
    .bind(ticket)
    .bind(tenant)
    .fetch_all(db)
    .await?;
    let open = children.iter().filter(|c| !is_done(&c.status)).count();
    Ok(json!({ "parent": parent, "children": children, "open_children": open }))
}

pub fn is_done(status: &str) -> bool {
    matches!(status, "solved" | "closed")
}

/// Put `child` under `parent` (or, with `None`, take it out), refusing anything that would build a
/// second level or a loop.
pub async fn link(
    conn: &mut PgConnection,
    tenant: Uuid,
    child: Uuid,
    parent: Option<Uuid>,
) -> Result<(), AppError> {
    // Lock both rows in a fixed order so two people linking the same pair cannot deadlock.
    let rows: Vec<(Uuid, Option<i32>, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "SELECT id, number, parent_id, merged_into_id FROM tickets
          WHERE tenant_id = $1 AND (id = $2 OR id = $3) ORDER BY id FOR UPDATE",
    )
    .bind(tenant)
    .bind(child)
    .bind(parent)
    .fetch_all(&mut *conn)
    .await?;
    let row = |id: Uuid| {
        rows.iter()
            .find(|r| r.0 == id)
            .ok_or_else(|| AppError::NotFound("Ticket not found".into()))
    };
    let c = row(child)?;
    let Some(parent) = parent else {
        sqlx::query("UPDATE tickets SET parent_id = NULL, updated_at = now() WHERE id = $1")
            .bind(child)
            .execute(&mut *conn)
            .await?;
        if let Some(was) = c.2 {
            event(conn, child, "No longer part of its parent ticket.").await?;
            event(
                conn,
                was,
                &format!(
                    "CS-{} is no longer a child of this ticket.",
                    c.1.unwrap_or(0)
                ),
            )
            .await?;
        }
        return Ok(());
    };
    if parent == child {
        return Err(AppError::BadRequest(
            "A ticket cannot be its own parent.".into(),
        ));
    }
    let p = row(parent)?;
    if c.3.is_some() || p.3.is_some() {
        return Err(AppError::BadRequest(
            "One of these tickets was merged into another one. Use that one instead.".into(),
        ));
    }
    if p.2.is_some() {
        return Err(AppError::BadRequest(format!(
            "CS-{} is itself a child ticket. Link to its parent instead.",
            p.1.unwrap_or(0)
        )));
    }
    let has_children: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM tickets WHERE parent_id = $1)")
            .bind(child)
            .fetch_one(&mut *conn)
            .await?;
    if has_children {
        return Err(AppError::BadRequest(
            "This ticket has children of its own, so it cannot become a child.".into(),
        ));
    }
    sqlx::query("UPDATE tickets SET parent_id = $2, updated_at = now() WHERE id = $1")
        .bind(child)
        .bind(parent)
        .execute(&mut *conn)
        .await?;
    event(
        conn,
        child,
        &format!("Linked under CS-{}.", p.1.unwrap_or(0)),
    )
    .await?;
    event(
        conn,
        parent,
        &format!("CS-{} is now a child of this ticket.", c.1.unwrap_or(0)),
    )
    .await?;
    Ok(())
}

/// Asked before a ticket is solved or closed. `choice` is what the person answered about the open
/// children; no answer while there are some is refused in words that name the question.
pub async fn settle_children(
    conn: &mut PgConnection,
    tenant: Uuid,
    parent: Uuid,
    new_status: &str,
    choice: Option<&str>,
) -> Result<u64, AppError> {
    if !is_done(new_status) {
        return Ok(0);
    }
    if let Some(c) = choice {
        if c != "close" && c != "leave" {
            return Err(AppError::BadRequest(
                "children is either \"close\" or \"leave\"".into(),
            ));
        }
    }
    let open: Vec<(Uuid, Option<i32>)> = sqlx::query_as(
        "SELECT id, number FROM tickets WHERE parent_id = $1 AND tenant_id = $2
            AND status NOT IN ('solved', 'closed') ORDER BY number FOR UPDATE",
    )
    .bind(parent)
    .bind(tenant)
    .fetch_all(&mut *conn)
    .await?;
    if open.is_empty() || choice == Some("leave") {
        return Ok(0);
    }
    let names = open
        .iter()
        .map(|o| format!("CS-{}", o.1.unwrap_or(0)))
        .collect::<Vec<_>>()
        .join(", ");
    if choice.is_none() {
        return Err(AppError::Conflict(format!(
            "This ticket still has open child tickets: {names}. Close them too (children: \"close\") or leave them open (children: \"leave\")."
        )));
    }
    for (id, _) in &open {
        sqlx::query(
            "UPDATE tickets SET status = $2, solved_at = COALESCE(solved_at, now()), updated_at = now() WHERE id = $1",
        )
        .bind(id)
        .bind(new_status)
        .execute(&mut *conn)
        .await?;
        event(conn, *id, "Closed together with its parent ticket.").await?;
    }
    event(
        conn,
        parent,
        &format!("Child tickets closed with this one: {names}."),
    )
    .await?;
    Ok(open.len() as u64)
}

#[derive(Debug, Deserialize)]
pub struct ParentBody {
    pub parent_id: Option<Uuid>,
}

/// PUT /api/tickets/:id/parent — link under a parent; `parent_id: null` takes it out.
pub async fn set_parent(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(ticket): Path<Uuid>,
    Json(b): Json<ParentBody>,
) -> ApiResult<Json<Value>> {
    let tenant = mine(&s.db, &c, ticket).await?;
    if let Some(p) = b.parent_id {
        mine(&s.db, &c, p).await?;
    }
    let mut tx = s.db.begin().await?;
    link(&mut tx, tenant, ticket, b.parent_id).await?;
    tx.commit().await?;
    Ok(Json(family(&s.db, tenant, ticket).await?))
}

#[derive(Debug, Deserialize)]
pub struct ChildBody {
    pub subject: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub priority: Option<String>,
}

/// POST /api/tickets/:id/children — split off a piece of the work. The customer is carried over; the
/// child is routed like any new ticket, which is the point: a billing question inside a technical
/// ticket reaches somebody who does billing.
pub async fn add_child(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(parent): Path<Uuid>,
    Json(b): Json<ChildBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let tenant = mine(&s.db, &c, parent).await?;
    let subject = crate::security::free_text::single_line(&b.subject, "Subject", 300)?;
    let description = crate::security::free_text::strip_nul(&b.description);
    if let Some(p) = b.priority.as_deref() {
        one_of(p, &PRIORITIES, "priority")?;
    }
    let mut tx = s.db.begin().await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO tickets (tenant_id, subject, description, status, priority, source, contact_id, contact_email, contact_name, category, language)
         SELECT tenant_id, $3, $4, 'new', COALESCE($5, priority), 'manual', contact_id, contact_email, contact_name, COALESCE($6, category), language
           FROM tickets WHERE id = $1 AND tenant_id = $2 RETURNING id",
    )
    .bind(parent)
    .bind(tenant)
    .bind(&subject)
    .bind(&description)
    .bind(&b.priority)
    .bind(b.category.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_lowercase))
    .fetch_one(&mut *tx)
    .await?;
    link(&mut tx, tenant, id, Some(parent)).await?;
    tx.commit().await?;
    routing::route(&s.db, id, false).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "ticket_id": id, "family": family(&s.db, tenant, parent).await? })),
    ))
}

fn one_of(v: &str, allowed: &[&str], what: &str) -> Result<(), AppError> {
    if allowed.contains(&v) {
        return Ok(());
    }
    Err(AppError::Validation(format!(
        "\"{v}\" is not a {what}; use one of: {}",
        allowed.join(", ")
    )))
}

// ── scenarios ────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Act {
    SetStatus {
        status: String,
    },
    SetPriority {
        priority: String,
    },
    /// `null` = whoever presses the button
    Assign {
        user_id: Option<Uuid>,
    },
    Unassign,
    SetCategory {
        category: String,
    },
    AddTag {
        tag: String,
    },
    AddNote {
        text: String,
    },
    /// A saved answer, placed in the reply box for the person to read and send.
    InsertReply {
        canned_id: Uuid,
    },
}

async fn check_acts(db: &PgPool, tenant: Uuid, acts: &[Act]) -> Result<(), AppError> {
    if acts.is_empty() || acts.len() > 20 {
        return Err(AppError::Validation(
            "A scenario needs between 1 and 20 actions.".into(),
        ));
    }
    for a in acts {
        let (ok, why): (bool, &str) = match a {
            Act::SetStatus { status } => {
                one_of(status, &STATUSES, "ticket status")?;
                (true, "")
            }
            Act::SetPriority { priority } => {
                one_of(priority, &PRIORITIES, "priority")?;
                (true, "")
            }
            Act::Assign { user_id: Some(u) } => (
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE id = $1 AND tenant_id = $2 AND is_active)")
                    .bind(u)
                    .bind(tenant)
                    .fetch_one(db)
                    .await?,
                "That teammate is not in this account.",
            ),
            Act::InsertReply { canned_id } => (
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM helpdesk_canned_replies WHERE id = $1 AND tenant_id = $2)")
                    .bind(canned_id)
                    .bind(tenant)
                    .fetch_one(db)
                    .await?,
                "That saved answer no longer exists.",
            ),
            Act::SetCategory { category: t } | Act::AddTag { tag: t } | Act::AddNote { text: t } => {
                (!t.trim().is_empty() && !t.contains('\0'), "Fill in every action, or remove the empty one.")
            }
            Act::Assign { user_id: None } | Act::Unassign => (true, ""),
        };
        if !ok {
            return Err(AppError::Validation(why.into()));
        }
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
pub struct ScenarioBody {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub actions: Vec<Act>,
    #[serde(default)]
    pub position: i32,
}

pub async fn list_scenarios(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let rows: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id', id, 'name', name, 'description', description, 'actions', actions,
                'position', position, 'use_count', use_count)
           FROM ticket_scenarios WHERE tenant_id = $1 ORDER BY position, use_count DESC, name",
    )
    .bind(tenant_of(&c)?)
    .fetch_all(&s.db)
    .await?;
    Ok(Json(json!({ "scenarios": rows })))
}

async fn save_scenario(
    s: &AppState,
    c: &Claims,
    id: Option<Uuid>,
    b: ScenarioBody,
) -> ApiResult<Json<Value>> {
    admin_only(c)?;
    let tenant = tenant_of(c)?;
    let name = crate::security::free_text::single_line(&b.name, "Scenario name", 120)?;
    check_acts(&s.db, tenant, &b.actions).await?;
    let id: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO ticket_scenarios (id, tenant_id, name, description, actions, position, created_by)
         SELECT COALESCE($1, gen_random_uuid()), $2, $3, $4, $5, $6, $7
          WHERE $1 IS NULL OR EXISTS (SELECT 1 FROM ticket_scenarios WHERE id = $1 AND tenant_id = $2)
         ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name, description = EXCLUDED.description,
               actions = EXCLUDED.actions, position = EXCLUDED.position, updated_at = now()
         RETURNING id",
    )
    .bind(id)
    .bind(tenant)
    .bind(&name)
    .bind(crate::security::free_text::strip_nul(&b.description))
    .bind(json!(b.actions))
    .bind(b.position)
    .bind(Uuid::parse_str(&c.sub).ok())
    .fetch_optional(&s.db)
    .await
    .map_err(|e| match e {
        sqlx::Error::Database(ref d) if d.code().as_deref() == Some("23505") => {
            AppError::Duplicate("Another scenario already has that name.".into())
        }
        e => AppError::Database(e),
    })?;
    let id = id.ok_or_else(|| AppError::NotFound("Scenario not found".into()))?;
    Ok(Json(json!({ "id": id, "name": name })))
}

pub async fn create_scenario(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<ScenarioBody>,
) -> ApiResult<Json<Value>> {
    save_scenario(&s, &c, None, b).await
}
pub async fn update_scenario(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(b): Json<ScenarioBody>,
) -> ApiResult<Json<Value>> {
    save_scenario(&s, &c, Some(id), b).await
}
pub async fn delete_scenario(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    admin_only(&c)?;
    sqlx::query("DELETE FROM ticket_scenarios WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant_of(&c)?)
        .execute(&s.db)
        .await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Default, Deserialize)]
pub struct RunBody {
    /// Only needed when the scenario closes a ticket that has open children.
    #[serde(default)]
    pub children: Option<String>,
}

/// What a scenario did, and the text to put in the reply box when it carries one.
#[derive(Debug, Default)]
pub struct Ran {
    pub reply: Option<Uuid>,
    pub tag: Option<Uuid>,
    pub contact: Option<Uuid>,
}

pub async fn run_acts(
    conn: &mut PgConnection,
    tenant: Uuid,
    user: Option<Uuid>,
    ticket: Uuid,
    acts: &[Act],
    children: Option<&str>,
) -> Result<Ran, AppError> {
    let mut out = Ran::default();
    let contact: Option<Uuid> = sqlx::query_scalar(
        "SELECT contact_id FROM tickets WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
    )
    .bind(ticket)
    .bind(tenant)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| AppError::NotFound("Ticket not found".into()))?;
    out.contact = contact;
    for a in acts {
        match a {
            Act::SetStatus { status } => {
                one_of(status, &STATUSES, "ticket status")?;
                settle_children(conn, tenant, ticket, status, children).await?;
                sqlx::query(
                    "UPDATE tickets SET status = $2, solved_at = CASE WHEN $2 IN ('solved', 'closed') THEN COALESCE(solved_at, now()) END WHERE id = $1",
                )
                .bind(ticket)
                .bind(status)
                .execute(&mut *conn)
                .await?;
            }
            Act::SetPriority { priority } => {
                one_of(priority, &PRIORITIES, "priority")?;
                sqlx::query("UPDATE tickets SET priority = $2 WHERE id = $1")
                    .bind(ticket)
                    .bind(priority)
                    .execute(&mut *conn)
                    .await?;
            }
            Act::Assign { user_id } => {
                let who = user_id.or(user);
                let ok: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM users WHERE id = $1 AND tenant_id = $2 AND is_active)",
                )
                .bind(who)
                .bind(tenant)
                .fetch_one(&mut *conn)
                .await?;
                if !ok {
                    return Err(AppError::Validation(
                        "The teammate this scenario assigns to is no longer active.".into(),
                    ));
                }
                sqlx::query("UPDATE tickets SET assigned_to = $2, routed_at = COALESCE(routed_at, now()) WHERE id = $1")
                    .bind(ticket)
                    .bind(who)
                    .execute(&mut *conn)
                    .await?;
            }
            Act::Unassign => {
                sqlx::query("UPDATE tickets SET assigned_to = NULL WHERE id = $1")
                    .bind(ticket)
                    .execute(&mut *conn)
                    .await?;
            }
            Act::SetCategory { category } => {
                sqlx::query("UPDATE tickets SET category = $2 WHERE id = $1")
                    .bind(ticket)
                    .bind(category.trim().to_lowercase())
                    .execute(&mut *conn)
                    .await?;
            }
            Act::AddTag { tag } => {
                let tag = tag.trim();
                let found: Option<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM tags WHERE tenant_id = $1 AND lower(name) = lower($2) LIMIT 1",
                )
                .bind(tenant)
                .bind(tag)
                .fetch_optional(&mut *conn)
                .await?;
                let id = match found {
                    Some(id) => id,
                    None => {
                        sqlx::query_scalar("INSERT INTO tags (id, tenant_id, name) VALUES (gen_random_uuid(), $1, $2) RETURNING id")
                            .bind(tenant)
                            .bind(tag)
                            .fetch_one(&mut *conn)
                            .await?
                    }
                };
                sqlx::query(
                    "INSERT INTO tag_assignments (id, tag_id, entity_type, entity_id, tenant_id, assigned_by)
                     VALUES (gen_random_uuid(), $1, 'ticket', $2, $3, $4)
                     ON CONFLICT (tag_id, entity_type, entity_id, tenant_id) DO NOTHING",
                )
                .bind(id)
                .bind(ticket)
                .bind(tenant)
                .bind(user)
                .execute(&mut *conn)
                .await?;
                out.tag = Some(id);
            }
            Act::AddNote { text } => {
                sqlx::query("INSERT INTO ticket_messages (ticket_id, sender_type, kind, message, author_id) VALUES ($1, 'agent', 'note', $2, $3)")
                    .bind(ticket)
                    .bind(text)
                    .bind(user)
                    .execute(&mut *conn)
                    .await?;
            }
            Act::InsertReply { canned_id } => out.reply = Some(*canned_id),
        }
    }
    sqlx::query("UPDATE tickets SET updated_at = now() WHERE id = $1")
        .bind(ticket)
        .execute(&mut *conn)
        .await?;
    Ok(out)
}

/// POST /api/tickets/:id/scenarios/:sid — one click. Answers `reply_text` when the scenario carries a
/// saved answer; it is filled in for this customer and nothing has been sent.
pub async fn run_scenario(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path((ticket, sid)): Path<(Uuid, Uuid)>,
    body: Option<Json<RunBody>>,
) -> ApiResult<Json<Value>> {
    let tenant = mine(&s.db, &c, ticket).await?;
    let user = Uuid::parse_str(&c.sub).ok();
    let children = body.and_then(|Json(b)| b.children);
    let mut tx = s.db.begin().await?;
    let (name, actions): (String, Value) = sqlx::query_as(
        "UPDATE ticket_scenarios SET use_count = use_count + 1 WHERE id = $1 AND tenant_id = $2 RETURNING name, actions",
    )
    .bind(sid)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound("Scenario not found".into()))?;
    let acts: Vec<Act> = serde_json::from_value(actions)
        .map_err(|_| AppError::Validation("This scenario needs to be saved again.".into()))?;
    let ran = run_acts(&mut tx, tenant, user, ticket, &acts, children.as_deref()).await?;
    event(&mut tx, ticket, &format!("Scenario \"{name}\" was run.")).await?;
    tx.commit().await?;

    let reply_text = match ran.reply {
        Some(id) => Some(
            crate::helpdesk::canned::render_handler(
                State(s.clone()),
                Extension(c.clone()),
                Path(id),
                Json(crate::helpdesk::canned::RenderBody { ticket_id: ticket }),
            )
            .await?
            .0["text"]
                .clone(),
        ),
        None => None,
    };
    Ok(Json(json!({ "ran": name, "reply_text": reply_text })))
}

// ── routing: skills, rules, queues ───────────────────────────────────────────────────────────

pub async fn routing_overview(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    admin_only(&c)?;
    let tenant = tenant_of(&c)?;
    let mut conn = s.db.acquire().await?;
    let rules = routing::rules(&mut conn, tenant).await?;
    let people: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('user_id', u.id, 'name', COALESCE(NULLIF(btrim(u.name), ''), u.email),
                'skills', COALESCE(a.skills, '{}'), 'takes_tickets', COALESCE(a.takes_tickets, true), 'max_open', a.max_open,
                'open_now', (SELECT count(*) FROM tickets t WHERE t.assigned_to = u.id AND t.tenant_id = $1
                              AND t.status IN ('new', 'open', 'pending', 'on_hold')))
           FROM users u LEFT JOIN helpdesk_agents a ON a.user_id = u.id AND a.tenant_id = $1
          WHERE u.tenant_id = $1 AND u.is_active AND u.closed_at IS NULL ORDER BY u.name",
    )
    .bind(tenant)
    .fetch_all(&mut *conn)
    .await?;
    let queues: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id', q.id, 'name', q.name, 'waiting', (SELECT count(*) FROM tickets t
                 WHERE t.queue_id = q.id AND t.assigned_to IS NULL AND t.status IN ('new', 'open', 'pending', 'on_hold')))
           FROM helpdesk_queues q WHERE q.tenant_id = $1 ORDER BY q.name",
    )
    .bind(tenant)
    .fetch_all(&mut *conn)
    .await?;
    let settings: Option<(bool, Option<Uuid>)> = sqlx::query_as(
        "SELECT enabled, fallback_queue_id FROM helpdesk_routing_settings WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_optional(&mut *conn)
    .await?;
    let (enabled, fallback) = settings.unwrap_or((true, None));
    Ok(Json(
        json!({ "enabled": enabled, "fallback_queue_id": fallback, "rules": rules, "people": people, "queues": queues,
        "channels": ["email", "widget", "form", "portal", "manual", "agent", "api"] }),
    ))
}

#[derive(Debug, Deserialize)]
pub struct SettingsBody {
    pub enabled: bool,
    pub fallback_queue_id: Option<Uuid>,
}

async fn own_queue(db: &PgPool, tenant: Uuid, queue: Option<Uuid>) -> Result<(), AppError> {
    let ok: bool = sqlx::query_scalar(
        "SELECT $1::uuid IS NULL OR EXISTS (SELECT 1 FROM helpdesk_queues WHERE id = $1 AND tenant_id = $2)",
    )
    .bind(queue)
    .bind(tenant)
    .fetch_one(db)
    .await?;
    if ok {
        Ok(())
    } else {
        Err(AppError::Validation(
            "Pick one of this account's queues.".into(),
        ))
    }
}

pub async fn save_routing_settings(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<SettingsBody>,
) -> ApiResult<Json<Value>> {
    admin_only(&c)?;
    let tenant = tenant_of(&c)?;
    own_queue(&s.db, tenant, b.fallback_queue_id).await?;
    sqlx::query(
        "INSERT INTO helpdesk_routing_settings (tenant_id, enabled, fallback_queue_id) VALUES ($1, $2, $3)
         ON CONFLICT (tenant_id) DO UPDATE SET enabled = $2, fallback_queue_id = $3, updated_at = now()",
    )
    .bind(tenant)
    .bind(b.enabled)
    .bind(b.fallback_queue_id)
    .execute(&s.db)
    .await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Deserialize)]
pub struct QueueBody {
    pub name: String,
}

pub async fn create_queue(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<QueueBody>,
) -> ApiResult<Json<Value>> {
    admin_only(&c)?;
    let name = crate::security::free_text::single_line(&b.name, "Queue name", 80)?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO helpdesk_queues (tenant_id, name) VALUES ($1, $2)
         ON CONFLICT (tenant_id, name) DO UPDATE SET name = EXCLUDED.name RETURNING id",
    )
    .bind(tenant_of(&c)?)
    .bind(&name)
    .fetch_one(&s.db)
    .await?;
    Ok(Json(json!({ "id": id, "name": name })))
}

async fn save_rule(
    s: &AppState,
    c: &Claims,
    id: Option<Uuid>,
    b: routing::RuleBody,
) -> ApiResult<Json<Value>> {
    admin_only(c)?;
    let tenant = tenant_of(c)?;
    let name = crate::security::free_text::single_line(&b.name, "Rule name", 120)?;
    let skill = clean(std::slice::from_ref(&b.skill))
        .pop()
        .ok_or_else(|| AppError::Validation("Choose the skill this rule needs.".into()))?;
    own_queue(&s.db, tenant, b.queue_id).await?;
    let id: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO helpdesk_routing_rules (id, tenant_id, name, position, is_active, categories, languages, channels, keywords, skill, queue_id)
         SELECT COALESCE($1, gen_random_uuid()), $2, $3,
                COALESCE($4, (SELECT COALESCE(max(position), 0) + 1 FROM helpdesk_routing_rules WHERE tenant_id = $2)),
                COALESCE($5, true), $6, $7, $8, $9, $10, $11
          WHERE $1 IS NULL OR EXISTS (SELECT 1 FROM helpdesk_routing_rules WHERE id = $1 AND tenant_id = $2)
         ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name, position = COALESCE($4, helpdesk_routing_rules.position),
               is_active = COALESCE($5, helpdesk_routing_rules.is_active), categories = EXCLUDED.categories, languages = EXCLUDED.languages,
               channels = EXCLUDED.channels, keywords = EXCLUDED.keywords, skill = EXCLUDED.skill, queue_id = EXCLUDED.queue_id, updated_at = now()
         RETURNING id",
    )
    .bind(id)
    .bind(tenant)
    .bind(&name)
    .bind(b.position)
    .bind(b.is_active)
    .bind(clean(&b.categories))
    .bind(clean(&b.languages))
    .bind(clean(&b.channels))
    .bind(clean(&b.keywords))
    .bind(&skill)
    .bind(b.queue_id)
    .fetch_optional(&s.db)
    .await?;
    let id = id.ok_or_else(|| AppError::NotFound("Rule not found".into()))?;
    let who: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM helpdesk_agents WHERE tenant_id = $1 AND takes_tickets AND $2 = ANY (skills)",
    )
    .bind(tenant)
    .bind(&skill)
    .fetch_one(&s.db)
    .await?;
    Ok(Json(json!({ "id": id, "people_with_skill": who,
        "warning": (who == 0).then(|| format!("Nobody has the skill \"{skill}\" yet, so these tickets will wait in the queue.")) })))
}

pub async fn create_routing_rule(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<routing::RuleBody>,
) -> ApiResult<Json<Value>> {
    save_rule(&s, &c, None, b).await
}
pub async fn update_routing_rule(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(b): Json<routing::RuleBody>,
) -> ApiResult<Json<Value>> {
    save_rule(&s, &c, Some(id), b).await
}
pub async fn delete_routing_rule(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    admin_only(&c)?;
    sqlx::query("DELETE FROM helpdesk_routing_rules WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant_of(&c)?)
        .execute(&s.db)
        .await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Deserialize)]
pub struct AgentBody {
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default = "yes")]
    pub takes_tickets: bool,
    #[serde(default)]
    pub max_open: Option<i32>,
}
fn yes() -> bool {
    true
}

/// PUT /api/ticket-routing/people/:user_id — what this person is good at.
pub async fn save_agent(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(user): Path<Uuid>,
    Json(b): Json<AgentBody>,
) -> ApiResult<Json<Value>> {
    admin_only(&c)?;
    if b.max_open.is_some_and(|n| n < 1) {
        return Err(AppError::Validation(
            "The most open tickets has to be 1 or more, or blank.".into(),
        ));
    }
    let skills = clean(&b.skills);
    let done = sqlx::query(
        "INSERT INTO helpdesk_agents (tenant_id, user_id, skills, takes_tickets, max_open)
         SELECT $1, u.id, $3, $4, $5 FROM users u WHERE u.id = $2 AND u.tenant_id = $1
         ON CONFLICT (tenant_id, user_id) DO UPDATE SET skills = $3, takes_tickets = $4, max_open = $5, updated_at = now()",
    )
    .bind(tenant_of(&c)?)
    .bind(user)
    .bind(&skills)
    .bind(b.takes_tickets)
    .bind(b.max_open)
    .execute(&s.db)
    .await?;
    if done.rows_affected() == 0 {
        return Err(AppError::NotFound(
            "That teammate is not in this account.".into(),
        ));
    }
    Ok(Json(json!({ "skills": skills })))
}

/// GET /api/tickets/spam-held — WHAT THE BOT TRAPS HELD (David 2026-12-31).
///
/// The traps store a suspicious submission and stay quiet, which is right for bots and wrong for a
/// real lead nobody can see. This is the list behind the counter on Today and in the console, so a
/// held message is visible to a person even though nothing was sent, routed or alerted.
pub async fn spam_held_list(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let rows: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object(
                'id', id, 'number', number, 'subject', subject,
                'description', left(coalesce(description, ''), 500),
                'contact_email', contact_email, 'source', source,
                'spam_reason', spam_reason, 'created_at', created_at)
           FROM tickets
          WHERE tenant_id = $1 AND spam_held = true
          ORDER BY created_at DESC
          LIMIT 100",
    )
    .bind(tenant_of(&c)?)
    .fetch_all(&s.db)
    .await?;
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tickets WHERE tenant_id = $1 AND spam_held = true",
    )
    .bind(tenant_of(&c)?)
    .fetch_one(&s.db)
    .await?;
    Ok(Json(json!({ "count": count, "held": rows })))
}

/// POST /api/tickets/{id}/not-spam — "this is a real lead" (David 2026-12-31).
///
/// Clears the hold: the ticket becomes an ordinary one in the queue, and the routing pass runs on
/// it exactly as it would have on arrival, so a lead the traps held too eagerly gets the same
/// treatment it would have had. Nothing is sent to the customer by this — it only makes the ticket
/// visible and routable.
pub async fn spam_held_release(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let released: Option<(i32, Option<String>)> = sqlx::query_as(
        "UPDATE tickets
            SET spam_held = false, spam_reason = NULL, updated_at = now()
          WHERE id = $1 AND tenant_id = $2 AND spam_held = true
         RETURNING number, subject",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&s.db)
    .await?;
    let Some((number, subject)) = released else {
        return Err(AppError::NotFound(
            "That message is not being held — nothing to release.".into(),
        ));
    };
    // Route it now, exactly as an arriving ticket would have been.
    if let Err(e) = routing::route(&s.db, id, false).await {
        tracing::warn!(ticket = %id, error = %e, "released from spam hold but routing failed");
    }
    Ok(Json(json!({
        "released": true,
        "number": number,
        "subject": subject,
    })))
}

/// THE DAILY HELD-MESSAGE SUMMARY (David 2026-01-01).
///
/// The traps keep a suspicious public-form submission out of the bell, which is right — but a held
/// message is called "held" and not "dropped", so the workspace owner must be told it is there.
/// ONE in-app notice per workspace per day, only when something is held, addressed to the workspace
/// owner (the same owner rule the stop rules use). Idempotent: a second pass on the same day sees
/// the notice it wrote and skips. Returns how many notices were written.
pub async fn held_daily_summary(db: &PgPool) -> Result<usize, sqlx::Error> {
    let rows: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT tenant_id, count(*)::bigint
           FROM tickets
          WHERE spam_held = true
          GROUP BY tenant_id",
    )
    .fetch_all(db)
    .await?;
    let mut sent = 0usize;
    for (tenant, count) in rows {
        let owner: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM users
              WHERE tenant_id = $1 AND COALESCE(is_active, true)
              ORDER BY (role = 'owner') DESC, created_at ASC
              LIMIT 1",
        )
        .bind(tenant)
        .fetch_optional(db)
        .await?;
        let Some(user) = owner else { continue };
        let already: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM notifications
              WHERE tenant_id = $1 AND notification_type = 'spam_held_daily'
                AND created_at >= date_trunc('day', now())
              LIMIT 1",
        )
        .bind(tenant)
        .fetch_optional(db)
        .await?;
        if already.is_some() {
            continue;
        }
        let title = if count == 1 {
            "1 message held for review".to_string()
        } else {
            format!("{count} messages held for review")
        };
        let message = if count == 1 {
            "1 message sent through a public form looked like spam and is being held. Open Tickets to read it, and press “Not spam” if it is a real lead."
                .to_string()
        } else {
            format!(
                "{count} messages sent through public forms looked like spam and are being held. Open Tickets to read them, and press “Not spam” on any real lead."
            )
        };
        let done = sqlx::query(
            "INSERT INTO notifications
                   (tenant_id, user_id, title, message, body, notification_type, read, is_read, metadata)
             VALUES ($1, $2, $3, $4, $4, 'spam_held_daily', false, false,
                     jsonb_build_object('held_count', $5::bigint))",
        )
        .bind(tenant)
        .bind(user)
        .bind(&title)
        .bind(&message)
        .bind(count)
        .execute(db)
        .await?;
        sent += done.rows_affected() as usize;
    }
    Ok(sent)
}
