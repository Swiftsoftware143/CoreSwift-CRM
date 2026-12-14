//! THE AI'S MULTI-ACTION LAYER — one instruction, several actions, nothing written until a human
//! confirms (David 2026-12-13, roadmap idea 2).
//!
//! Four rules, and each is a line of code here rather than a hope:
//!
//! * **The model proposes; it never executes.** `preview` asks the model for a plan, checks every step
//!   against a closed allow-list, and STORES it. Nothing in the product is touched by `preview`.
//! * **The client cannot edit a plan.** `apply` takes an id and nothing else, so a tampered browser
//!   cannot turn "file this in Invoices" into a different set of writes. The plan it applies is the
//!   one the server wrote.
//! * **One plan applies once.** The UPDATE that claims the plan is conditional on `applied_at IS NULL`,
//!   so a double press files once — not twice, and never a second ticket.
//! * **NOTHING SENDS MAIL.** There is no send op in the vocabulary at all. The only senders in this
//!   product are the private-email routes, and an assistant is not one of them.
//!
//! The vocabulary is deliberately small: file a message, create the folder it needs, mark read/unread,
//! star, open a ticket from the message, and assign that ticket to a colleague. Every one of those is
//! either reversible or a new row that a human can see and close.

use crate::ai::router;
use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, State},
    response::IntoResponse,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

/// The only operations the model may ask for. An op outside this list is refused with a sentence, and
/// the refusal is shown to the human — a silently dropped step would make the preview a lie.
const OPS: &[&str] = &[
    "create_folder",
    "file_message",
    "mark_read",
    "star",
    "open_ticket",
    "assign_ticket",
];

#[derive(Debug, Deserialize)]
pub struct PreviewRequest {
    /// The message the instruction is about ("file THIS, open a ticket from it").
    pub message_id: Option<Uuid>,
    pub instruction: String,
}

#[derive(Debug, Deserialize)]
pub struct ApplyRequest {
    pub plan_id: Uuid,
}

fn tid_of(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

/// Pull the first JSON object out of whatever the model said. Models wrap JSON in prose or in a code
/// fence even when told not to; the correction is mechanical, so it lives in one place instead of
/// being re-invented per caller (and a model reply with no JSON at all is an error, not an empty plan).
fn extract_plan(text: &str) -> Option<Value> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str(&text[start..=end]).ok()
}

/// A one-sentence description of a step, so the human reads what will happen instead of reading JSON.
fn describe(op: &str, args: &Value, message_subject: &str) -> String {
    let folder = args
        .get("folder")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    match op {
        "create_folder" => format!("Create the folder \"{folder}\"."),
        "file_message" => {
            format!("\"{message_subject}\" will be filed in the folder \"{folder}\".")
        }
        "mark_read" => {
            let read = args.get("read").and_then(Value::as_bool).unwrap_or(true);
            if read {
                format!("\"{message_subject}\" will be marked as read.")
            } else {
                format!("\"{message_subject}\" will be marked as unread.")
            }
        }
        "star" => {
            let starred = args.get("starred").and_then(Value::as_bool).unwrap_or(true);
            if starred {
                format!("\"{message_subject}\" will be starred.")
            } else {
                format!("\"{message_subject}\" will lose its star.")
            }
        }
        "open_ticket" => {
            let title = args
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or(message_subject);
            let priority = args
                .get("priority")
                .and_then(Value::as_str)
                .unwrap_or("normal");
            format!("A support ticket will be opened: \"{title}\" (priority {priority}).")
        }
        "assign_ticket" => {
            let who = args
                .get("assignee_email")
                .and_then(Value::as_str)
                .unwrap_or_default();
            format!("The ticket this plan opens will be assigned to {who}.")
        }
        other => format!("(unrecognised step \"{other}\")"),
    }
}

/// POST /api/ai/actions/preview — turn one instruction into a checked, stored plan.
pub async fn preview(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<PreviewRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = tid_of(&c)?;
    let instruction = r.instruction.trim().to_string();
    if instruction.is_empty() {
        return Err(AppError::Validation(
            "Type what you want done first.".into(),
        ));
    }
    let Some(message_id) = r.message_id else {
        return Err(AppError::Validation(
            "Pick the message first — these actions apply to one message, so the plan needs it."
                .into(),
        ));
    };

    // The message, read from the account's own rows. A message that is not this account's is a 404 and
    // never becomes model context.
    let row: Option<(String, String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT folder, coalesce(subject,''), coalesce(from_address,''), from_name, \
                left(coalesce(body_plain, snippet, ''), 3000) \
           FROM private_email_messages WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tid)
    .bind(message_id)
    .fetch_optional(&s.db)
    .await
    .map_err(AppError::Database)?;
    let Some((folder, subject, from_address, from_name, body)) = row else {
        return Err(AppError::NotFound("message".to_string()));
    };

    // The folders this account has, so the model can choose an existing one instead of inventing it.
    let folders: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM private_email_folders WHERE tenant_id = $1 ORDER BY name",
    )
    .bind(tid)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?;

    // The colleagues a ticket may be assigned to: only real people in this account.
    let people: Vec<(String, String)> = sqlx::query_as(
        "SELECT email, coalesce(name, email) FROM users WHERE tenant_id = $1 ORDER BY name LIMIT 50",
    )
    .bind(tid)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?;

    let system_prompt = format!(
        "You turn ONE instruction about ONE email into a JSON plan. Reply with JSON only, no prose.\n\
         Allowed steps and their arguments:\n\
         {{\"op\":\"create_folder\",\"folder\":\"<name>\"}}\n\
         {{\"op\":\"file_message\",\"folder\":\"<existing or created folder>\"}}\n\
         {{\"op\":\"mark_read\",\"read\":true|false}}\n\
         {{\"op\":\"star\",\"starred\":true|false}}\n\
         {{\"op\":\"open_ticket\",\"title\":\"<short title>\",\"priority\":\"low|normal|high|urgent\"}}\n\
         {{\"op\":\"assign_ticket\",\"assignee_email\":\"<one of the people listed>\"}}\n\
         Reply shape: {{\"actions\":[ ...steps in the order they must run... ]}}\n\
         Rules: use ONLY those ops; if the instruction also asks for something outside them, leave it out \
         (it will be reported as unsupported); file_message requires a folder that exists in the list or \
         that an earlier create_folder step makes; assign_ticket always follows an open_ticket in the same \
         plan; never invent a folder name, a person or a priority. Folders now: {folders:?}. \
         People: {people:?}."
    );
    let user_prompt = format!(
        "The instruction: {instruction}\n\nMessage:\nIn folder: {folder}\nFrom: {}\nSubject: {}
\n\n{}",
        match from_name.as_deref() {
            Some(n) if !n.trim().is_empty() => format!("{n} <{from_address}>"),
            _ => from_address.clone(),
        },
        if subject.trim().is_empty() {
            "(no subject)"
        } else {
            subject.trim()
        },
        body.unwrap_or_default()
    );

    let answer = router::route_to_llm_tracked(
        &s.db,
        tid,
        "email_actions",
        "deepseek",
        &system_prompt,
        &user_prompt,
    )
    .await
    .map_err(AppError::Validation)?;
    let Some(parsed) = extract_plan(&answer) else {
        return Err(AppError::Validation(
            "The assistant did not return a plan this time — nothing was changed. Try wording it as \
             \"file this in Invoices and open a ticket\"."
                .into(),
        ));
    };
    let proposed = parsed
        .get("actions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    // Check every step. Refusals are kept and shown; a plan with nothing runnable is refused outright,
    // because a confirmation screen with nothing to confirm is worse than an error.
    let mut steps: Vec<Value> = Vec::new();
    let mut refusals: Vec<Value> = Vec::new();
    let mut created_folders: Vec<String> = Vec::new();
    let mut opens_ticket = false;
    for step in proposed {
        let op = step
            .get("op")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if !OPS.contains(&op.as_str()) {
            refusals.push(json!({
                "step": step,
                "reason": format!("The assistant can do filing, read/unread, starring, opening a ticket and assigning it — not \"{op}\".")
            }));
            continue;
        }
        let mut args = step.get("args").cloned().unwrap_or_else(|| step.clone());
        match op.as_str() {
            "create_folder" | "file_message" => {
                let folder = args
                    .get("folder")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if folder.is_empty() {
                    refusals.push(json!({"step": step, "reason": "That step names no folder."}));
                    continue;
                }
                let known = folders.iter().any(|f| f.eq_ignore_ascii_case(&folder))
                    || created_folders
                        .iter()
                        .any(|f| f.eq_ignore_ascii_case(&folder));
                if op == "file_message" && !known {
                    refusals.push(json!({
                        "step": step,
                        "reason": format!("\"{folder}\" is not a folder in this mailbox. Add a create_folder step, or use one of: {}.", folders.join(", "))
                    }));
                    continue;
                }
                if op == "create_folder" {
                    created_folders.push(folder.clone());
                }
                args["folder"] = json!(folder);
            }
            "mark_read" => {
                args["read"] = json!(args.get("read").and_then(Value::as_bool).unwrap_or(true));
            }
            "star" => {
                args["starred"] =
                    json!(args.get("starred").and_then(Value::as_bool).unwrap_or(true));
            }
            "open_ticket" => {
                let title = args
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(|t| t.chars().take(200).collect::<String>())
                    .unwrap_or_else(|| {
                        if subject.trim().is_empty() {
                            "Ticket from email".to_string()
                        } else {
                            subject.trim().chars().take(200).collect()
                        }
                    });
                let priority = args
                    .get("priority")
                    .and_then(Value::as_str)
                    .unwrap_or("normal")
                    .to_lowercase();
                if !["low", "normal", "high", "urgent"].contains(&priority.as_str()) {
                    refusals.push(json!({"step": step, "reason": format!("\"{priority}\" is not a ticket priority.")}));
                    continue;
                }
                args["title"] = json!(title);
                args["priority"] = json!(priority);
                opens_ticket = true;
            }
            "assign_ticket" => {
                let who = args
                    .get("assignee_email")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let known = people.iter().any(|(e, _)| e.eq_ignore_ascii_case(&who));
                if !open_ticket_step_ahead(&steps) {
                    refusals.push(json!({"step": step, "reason": "There is no ticket in this plan to assign — open one first."}));
                    continue;
                }
                if !known {
                    refusals.push(json!({
                        "step": step,
                        "reason": format!("{who} is not a person in this account. People here: {}.", people.iter().map(|(e, _)| e.as_str()).collect::<Vec<_>>().join(", "))
                    }));
                    continue;
                }
                args["assignee_email"] = json!(who);
            }
            _ => {}
        }
        steps.push(json!({
            "op": op,
            "args": args,
            "says": describe(&op, &args, if subject.trim().is_empty() { "(no subject)" } else { subject.trim() }),
        }));
    }
    let _ = opens_ticket;

    if steps.is_empty() {
        return Err(AppError::Validation(format!(
            "Nothing in that instruction can be done yet.{}",
            refusals
                .first()
                .and_then(|r| r.get("reason"))
                .and_then(Value::as_str)
                .map(|r| format!(" {r}"))
                .unwrap_or_default()
        )));
    }

    // The instruction travels WITH the plan: `apply` writes it into the ticket description, so the
    // ticket says what the human asked for and not merely that a machine made it.
    let plan = json!({ "steps": steps, "refused": refusals, "message_id": message_id, "instruction": instruction });
    let plan_id: Uuid = sqlx::query_scalar(
        "INSERT INTO ai_action_plans (tenant_id, instruction, message_id, plan, created_by)
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(tid)
    .bind(&instruction)
    .bind(message_id)
    .bind(&plan)
    .bind(Uuid::parse_str(&c.sub).ok())
    .fetch_one(&s.db)
    .await
    .map_err(AppError::Database)?;

    Ok(Json(json!({
        "plan_id": plan_id,
        "message": {
            "id": message_id,
            "subject": subject,
            "folder": folder,
        },
        "steps": plan["steps"],
        "refused": plan["refused"],
        "note": "Nothing has been changed yet. Confirm to run this plan.",
    })))
}

fn open_ticket_step_ahead(steps: &[Value]) -> bool {
    steps
        .iter()
        .any(|s| s.get("op").and_then(Value::as_str) == Some("open_ticket"))
}

/// POST /api/ai/actions/apply — run the stored plan, once.
pub async fn apply(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<ApplyRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = tid_of(&c)?;
    let actor = Uuid::parse_str(&c.sub).ok();

    // Claim the plan. Conditional on it not having been applied, so two presses run one plan.
    let claimed: Option<(Value, Option<Uuid>)> = sqlx::query_as(
        "UPDATE ai_action_plans SET applied_at = now(), applied_by = $3
          WHERE tenant_id = $1 AND id = $2 AND applied_at IS NULL
          RETURNING plan, message_id",
    )
    .bind(tid)
    .bind(r.plan_id)
    .bind(actor)
    .fetch_optional(&s.db)
    .await
    .map_err(AppError::Database)?;
    let Some((plan, message_id)) = claimed else {
        // Either it does not exist for this account, or it has already been run. Both answer with the
        // same sentence on purpose: the second press is not an error to debug, it is a no-op to report.
        return Err(AppError::Duplicate(
            "That plan has already been run (or is not yours). Nothing was changed twice.".into(),
        ));
    };

    let steps = plan
        .get("steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut done: Vec<Value> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    let mut opened_ticket: Option<Uuid> = None;
    for step in steps {
        let op = step.get("op").and_then(Value::as_str).unwrap_or("");
        let args = step.get("args").cloned().unwrap_or_else(|| json!({}));
        let outcome = match op {
            "create_folder" => {
                let name = args
                    .get("folder")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let path = format!("inbox/{}", name.to_lowercase());
                match sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO private_email_folders (tenant_id, path, name, parent)
                     SELECT $1, $2, $3, 'inbox'
                      WHERE NOT EXISTS (SELECT 1 FROM private_email_folders
                                         WHERE tenant_id = $1 AND lower(path) = lower($2))
                     RETURNING id",
                )
                .bind(tid)
                .bind(&path)
                .bind(name)
                .fetch_optional(&s.db)
                .await
                {
                    Ok(_) => Ok(json!({ "op": op, "ok": true, "folder": name })),
                    Err(e) => Err(e.to_string()),
                }
            }
            "file_message" => {
                let folder = args
                    .get("folder")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let (Some(mid), false) = (message_id, folder.trim().is_empty()) else {
                    failed.push(json!({"op": op, "error": "no message or no folder"}));
                    continue;
                };
                // The folder may be a subfolder the previous step created; the stored value keeps the
                // same shape the console writes, so counts and the rail agree.
                let stored = sqlx::query_scalar::<_, String>(
                    "SELECT path FROM private_email_folders
                      WHERE tenant_id = $1 AND (lower(name) = lower($2) OR lower(path) = lower($2)) LIMIT 1",
                )
                .bind(tid)
                .bind(folder)
                .fetch_optional(&s.db)
                .await
                .ok()
                .flatten()
                .unwrap_or_else(|| folder.to_lowercase());
                match sqlx::query(
                    "UPDATE private_email_messages SET folder = $3, updated_at = now()
                      WHERE tenant_id = $1 AND id = $2",
                )
                .bind(tid)
                .bind(mid)
                .bind(&stored)
                .execute(&s.db)
                .await
                {
                    Ok(_) => Ok(json!({ "op": op, "ok": true, "folder": stored })),
                    Err(e) => Err(e.to_string()),
                }
            }
            "mark_read" => {
                let read = args.get("read").and_then(Value::as_bool).unwrap_or(true);
                match (message_id, read) {
                    (Some(mid), read) => match sqlx::query(
                        "UPDATE private_email_messages SET is_read = $3, updated_at = now()
                          WHERE tenant_id = $1 AND id = $2",
                    )
                    .bind(tid)
                    .bind(mid)
                    .bind(read)
                    .execute(&s.db)
                    .await
                    {
                        Ok(_) => Ok(json!({ "op": op, "ok": true, "read": read })),
                        Err(e) => Err(e.to_string()),
                    },
                    (None, _) => Err("no message".to_string()),
                }
            }
            "star" => {
                let starred = args.get("starred").and_then(Value::as_bool).unwrap_or(true);
                match message_id {
                    Some(mid) => match sqlx::query(
                        "UPDATE private_email_messages SET is_starred = $3, updated_at = now()
                          WHERE tenant_id = $1 AND id = $2",
                    )
                    .bind(tid)
                    .bind(mid)
                    .bind(starred)
                    .execute(&s.db)
                    .await
                    {
                        Ok(_) => Ok(json!({ "op": op, "ok": true, "starred": starred })),
                        Err(e) => Err(e.to_string()),
                    },
                    None => Err("no message".to_string()),
                }
            }
            "open_ticket" => {
                let title = args
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("Ticket from email");
                let priority = args
                    .get("priority")
                    .and_then(Value::as_str)
                    .unwrap_or("normal");
                // The message's own sender becomes the ticket's contact details, so the ticket is not
                // an orphan: whoever wrote the email is who the ticket is about.
                let sender: Option<(String, Option<String>)> = match message_id {
                    Some(mid) => sqlx::query_as(
                        "SELECT coalesce(from_address,''), from_name FROM private_email_messages
                          WHERE tenant_id = $1 AND id = $2",
                    )
                    .bind(tid)
                    .bind(mid)
                    .fetch_optional(&s.db)
                    .await
                    .ok()
                    .flatten(),
                    None => None,
                };
                let (contact_email, contact_name) = sender.unwrap_or_default();
                match sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO tickets (tenant_id, subject, description, status, priority, source, contact_email, contact_name)
                     VALUES ($1, $2, $3, 'open', $4, 'email', $5, $6) RETURNING id",
                )
                .bind(tid)
                .bind(title)
                .bind(format!("Opened by the assistant from an email. Instruction: {}", plan.get("instruction").and_then(Value::as_str).unwrap_or("")))
                .bind(priority)
                .bind(&contact_email)
                .bind(&contact_name)
                .fetch_one(&s.db)
                .await
                {
                    Ok(id) => {
                        opened_ticket = Some(id);
                        Ok(json!({ "op": op, "ok": true, "ticket_id": id }))
                    }
                    Err(e) => Err(e.to_string()),
                }
            }
            "assign_ticket" => {
                let who = args
                    .get("assignee_email")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let Some(ticket) = opened_ticket else {
                    failed.push(json!({"op": op, "error": "no ticket was opened by this plan"}));
                    continue;
                };
                let person: Option<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM users WHERE tenant_id = $1 AND lower(email) = lower($2) LIMIT 1",
                )
                .bind(tid)
                .bind(who)
                .fetch_optional(&s.db)
                .await
                .map_err(AppError::Database)?;
                match person {
                    Some(uid) => match sqlx::query(
                        "UPDATE tickets SET assigned_to = $3, updated_at = now()
                          WHERE tenant_id = $1 AND id = $2",
                    )
                    .bind(tid)
                    .bind(ticket)
                    .bind(uid)
                    .execute(&s.db)
                    .await
                    {
                        Ok(_) => Ok(
                            json!({ "op": op, "ok": true, "ticket_id": ticket, "assignee": who }),
                        ),
                        Err(e) => Err(e.to_string()),
                    },
                    None => Err(format!("{who} is not a person in this account")),
                }
            }
            other => Err(format!("unknown step {other}")),
        };
        match outcome {
            Ok(v) => done.push(v),
            Err(e) => failed.push(json!({ "op": op, "error": e })),
        }
    }

    let result = json!({ "done": done, "failed": failed });
    let _ = sqlx::query("UPDATE ai_action_plans SET result = $3 WHERE tenant_id = $1 AND id = $2")
        .bind(tid)
        .bind(r.plan_id)
        .bind(&result)
        .execute(&s.db)
        .await;

    Ok(Json(json!({
        "plan_id": r.plan_id,
        "applied": result["done"],
        "failed": result["failed"],
        "message": if result["failed"].as_array().map(|f| f.is_empty()).unwrap_or(true) {
            "Done — every step ran."
        } else {
            "Some steps could not run; the rest were completed and are listed."
        },
    })))
}
