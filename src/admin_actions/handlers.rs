//! Chat action handlers — single endpoint to orchestrate multi-app flows

use axum::{
    extract::{Extension, Json, Path, Query, State},
    response::IntoResponse,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::Claims;
use crate::errors::{validate_pagination, ApiResult, AppError};
use crate::security::email_addr;
use crate::sql_json::row_json_dml;
use crate::AppState;

#[derive(Debug, Deserialize)]
pub struct ChatActionRequest {
    pub intent: String,
    pub params: serde_json::Value,
}

#[derive(Debug, Serialize)]
pub struct ChatActionResult {
    pub intent: String,
    pub success: bool,
    pub message: String,
    pub results: serde_json::Value,
    pub next_steps: Vec<StepPrompt>,
    pub missing_fields: Vec<FieldRequest>,
}

#[derive(Debug, Serialize)]
pub struct StepPrompt {
    pub step: String,
    pub description: String,
}

#[derive(Debug, Serialize)]
pub struct FieldRequest {
    pub field: String,
    pub label: String,
    pub field_type: String, // "text" | "email" | "number" | "select"
    pub required: bool,
    pub options: Option<Vec<String>>, // for select fields
}

/// POST /api/admin/chat-action — Execute a business action from chat
pub async fn execute_chat_action(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<ChatActionRequest>,
) -> ApiResult<impl IntoResponse> {
    // Every route in this router is gated by `auth::platform_admin` (see `super::router`), so a
    // caller that reaches this handler has already been resolved, from the database, as a platform
    // operator. The line that used to sit here —
    // `let _is_admin = c.role == "owner" || c.role == "admin";` — was bound to `_` and never read,
    // so the check it appeared to make never ran at all (kanban t_d5cf6cad).
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let result: Result<axum::response::Response, AppError> = match r.intent.as_str() {
        "create_tenant_account" => handle_create_tenant_account(&s, r.params)
            .await
            .map(IntoResponse::into_response),
        "build_campaign" => handle_build_campaign(&s, tenant_id, r.params)
            .await
            .map(IntoResponse::into_response),
        "sync_funnelswift_tag" => handle_sync_funnelswift_tag(&s, tenant_id, r.params)
            .await
            .map(IntoResponse::into_response),
        _ => Err(AppError::NotFound(format!("Unknown intent: {}", r.intent))),
    };
    result
}

/// GET /api/admin/chat-action/intents — List all available chat actions
pub async fn list_intents() -> ApiResult<impl IntoResponse> {
    Ok(Json(json!({
        "intents": [
            {
                "name": "create_tenant_account",
                "description": "Create a basic plan tenant account in CRM Swift",
                "required_fields": ["name", "email"],
                "optional_fields": ["password", "tenant_name", "plan_slug"],
                "auto_triggers": [
                    "Creates tenant",
                    "Creates user with owner role",
                    "Subscribes to basic/free plan",
                    "Auto-generates webhook token",
                    "Optionally triggers Ada welcome campaign"
                ],
                "example": {
                    "intent": "create_tenant_account",
                    "params": { "name": "Acme Agency", "email": "admin@acme.com" }
                }
            },
            {
                "name": "build_campaign",
                "description": "Build an email campaign with sequenced emails and FunnelSwift tag sync",
                "required_fields": ["name", "steps"],
                "optional_fields": ["funnelswift_tag", "funnelswift_sync", "description"],
                "auto_triggers": [
                    "Creates email campaign",
                    "Creates email steps (email1, email2, etc.)",
                    "Creates tag in CRM Swift",
                    "Creates campaign->tag trigger",
                    "Syncs tag to FunnelSwift",
                    "Activates campaign automatically"
                ],
                "example": {
                    "intent": "build_campaign",
                    "params": {
                        "name": "Florida Business Expo",
                        "funnelswift_tag": "Florida Business Expo",
                        "funnelswift_sync": true,
                        "steps": [
                            { "template_name": "email1", "subject": "Great meeting you!", "body": "Thanks for stopping by our booth...", "delay_days": 0 },
                            { "template_name": "email2", "subject": "Here's our offer", "body": "As promised, here's the details...", "delay_days": 3 },
                            { "template_name": "email3", "subject": "Last chance", "body": "Don't miss out on this...", "delay_days": 7 }
                        ]
                    }
                }
            },
            {
                "name": "sync_funnelswift_tag",
                "description": "Sync a tag from CRM Swift to FunnelSwift",
                "required_fields": ["tag_name", "action"],
                "optional_fields": ["source"],
                "example": {
                    "intent": "sync_funnelswift_tag",
                    "params": { "tag_name": "Florida Business Expo", "action": "create" }
                }
            }
        ]
    })))
}

// ── The operator's account mint (ONE writer for both doors) ──

/// A workspace minted by the operator from the console.
pub struct OperatorWorkspace {
    pub tenant_id: Uuid,
    pub tenant_name: String,
    pub user_id: Uuid,
    pub login_email: String,
    pub plan_slug: String,
    pub credentials_emailed: bool,
}

/// Mint a REAL workspace for a customer the operator is setting up by hand.
///
/// Measured 2026-12-01: the chat action's own mint wrote a tenant + user with a temp password it
/// then threw away, mailed nothing, and still answered "A password reset link has been sent." — an
/// operator-created workspace whose owner could never sign in, and a promise no code kept. That
/// mint also skipped every rule the shared writer enforces (validated name, plan row, account key,
/// credentials mail). So this function is the ONE place the console's new-workspace form and the
/// chat action mint an account: `auth::signup::create_account`, the SAME writer the public signup
/// and the tag-provisioning door use, then the SAME credentials mail.
pub async fn mint_workspace_for_operator(
    db: &sqlx::PgPool,
    name: &str,
    email: &str,
) -> Result<OperatorWorkspace, AppError> {
    let email = email_addr::normalize(email).map_err(AppError::Validation)?;
    if crate::tag_provision_handler::is_placeholder_address(&email) {
        return Err(AppError::Validation(format!(
            "'{email}' is an address that can never receive the sign-in email — use the customer's real address"
        )));
    }
    // One address, one login, forever: `users_email_key` is global. Naming the existing workspace is
    // what lets the operator act on it (assign the plan there) instead of minting a second one.
    if let Some((tenant_id,)) =
        sqlx::query_as::<_, (Uuid,)>("SELECT tenant_id FROM users WHERE lower(email) = $1 LIMIT 1")
            .bind(&email)
            .fetch_optional(db)
            .await?
    {
        return Err(AppError::Duplicate(format!(
            "a workspace already exists for {email} ({tenant_id}) — assign the plan to it from Tenants instead"
        )));
    }

    let entry_plan_slug = crate::tag_provision_handler::read_provisioning_settings(db)
        .await?
        .entry_plan_slug;
    let password = crate::tag_provision_handler::generate_password();

    let mut tx = db.begin().await?;
    let account = crate::auth::signup::create_account(
        db,
        &mut tx,
        crate::auth::signup::MintRequest {
            email: &email,
            name,
            password: &password,
            account_name: Some(name),
            account_slug: None,
            invite_token: None,
            into_tenant: None,
            entry_plan_slug: &entry_plan_slug,
            harness: None,
        },
    )
    .await?;
    tx.commit().await?;

    // The sign-in arrives by email — this press is the whole point of the mint. The mail reports
    // whether it was actually queued (`false` while the deployment's sending pause is on), so the
    // console can say the truth instead of promising a message that never left.
    let credentials_emailed = crate::auth::signup::send_credentials_email(
        db,
        account.tenant_id,
        &account.tenant_name,
        &email,
        name,
        &password,
    )
    .await;

    tracing::info!(
        tenant = %account.tenant_id,
        email = %email,
        plan = %entry_plan_slug,
        credentials_emailed,
        "operator minted a workspace from the console"
    );

    Ok(OperatorWorkspace {
        tenant_id: account.tenant_id,
        tenant_name: account.tenant_name,
        user_id: account.user.id,
        login_email: email,
        plan_slug: entry_plan_slug,
        credentials_emailed,
    })
}

/// Body of `POST /api/admin/workspaces` — the console's "New workspace" form.
#[derive(Debug, Deserialize)]
pub struct CreateWorkspaceBody {
    pub name: String,
    pub email: String,
}

/// `POST /api/admin/workspaces` — an operator sets a customer up by hand and the sign-in is mailed.
pub async fn create_workspace(
    State(s): State<AppState>,
    Json(body): Json<CreateWorkspaceBody>,
) -> ApiResult<impl IntoResponse> {
    let name = body.name.trim();
    if name.is_empty() {
        return Err(AppError::Validation("name: is required".into()));
    }
    let minted = mint_workspace_for_operator(&s.db, name, body.email.trim()).await?;
    Ok((
        axum::http::StatusCode::CREATED,
        Json(json!({
            "status": "created",
            "account_id": minted.tenant_id,
            "user_id": minted.user_id,
            "tenant_name": minted.tenant_name,
            "login_email": minted.login_email,
            "plan_slug": minted.plan_slug,
            "credentials_emailed": minted.credentials_emailed,
        })),
    ))
}

// ── Handler: create_tenant_account (chat) ──

async fn handle_create_tenant_account(
    s: &AppState,
    params: serde_json::Value,
) -> ApiResult<impl IntoResponse> {
    let name = params
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let email = params
        .get("email")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty());

    let mut missing = Vec::new();
    if name.is_none() {
        missing.push(FieldRequest {
            field: "name".into(),
            label: "Account/agency name".into(),
            field_type: "text".into(),
            required: true,
            options: None,
        });
    }
    if email.is_none() {
        missing.push(FieldRequest {
            field: "email".into(),
            label: "Admin email address".into(),
            field_type: "email".into(),
            required: true,
            options: None,
        });
    }

    if !missing.is_empty() {
        return Ok(Json(json!(ChatActionResult {
            intent: "create_tenant_account".into(),
            success: false,
            message: "Please provide the missing details:".into(),
            results: json!({}),
            next_steps: vec![],
            missing_fields: missing,
        })));
    }

    let minted =
        mint_workspace_for_operator(&s.db, name.unwrap_or_default(), email.unwrap_or_default())
            .await?;

    let message = if minted.credentials_emailed {
        format!(
            "Workspace '{}' created on the {} plan. The sign-in details were emailed to {}.",
            minted.tenant_name, minted.plan_slug, minted.login_email
        )
    } else {
        format!(
            "Workspace '{}' created on the {} plan, but the sign-in email could not be sent \
             (outbound mail is stopped). Switch sending on, then resend the credentials from the \
             workspace's own screen.",
            minted.tenant_name, minted.plan_slug
        )
    };

    Ok(Json(json!(ChatActionResult {
        intent: "create_tenant_account".into(),
        success: true,
        message,
        results: json!({
            "tenant_id": minted.tenant_id,
            "tenant_name": minted.tenant_name,
            "user_id": minted.user_id,
            "login_email": minted.login_email,
            "plan": minted.plan_slug,
            "credentials_emailed": minted.credentials_emailed,
        }),
        next_steps: vec![StepPrompt {
            step: "Assign the paid plan once payment is received".into(),
            description: "Modules & Plans → assign the plan the customer asked for".into(),
        }],
        missing_fields: vec![],
    })))
}

// ── Handler: build_campaign ──

async fn handle_build_campaign(
    s: &AppState,
    tenant_id: Uuid,
    params: serde_json::Value,
) -> ApiResult<impl IntoResponse> {
    let name = params.get("name").and_then(|v| v.as_str());
    let description = params.get("description").and_then(|v| v.as_str());
    let funnelswift_tag = params.get("funnelswift_tag").and_then(|v| v.as_str());
    let funnelswift_sync = params
        .get("funnelswift_sync")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let steps_val = params.get("steps");

    let mut missing = Vec::new();
    if name.is_none() {
        missing.push(FieldRequest {
            field: "name".into(),
            label: "Campaign name".into(),
            field_type: "text".into(),
            required: true,
            options: None,
        });
    }
    if steps_val
        .as_ref()
        .is_none_or(|v| !v.is_array() || v.as_array().is_none_or(|a| a.is_empty()))
    {
        missing.push(FieldRequest {
            field: "steps".into(),
            label: "Email steps (array of {template_name, subject, body, delay_days})".into(),
            field_type: "text".into(),
            required: true,
            options: None,
        });
    }

    if !missing.is_empty() {
        return Ok(Json(json!(ChatActionResult {
            intent: "build_campaign".into(),
            success: false,
            message: "Missing required fields:".into(),
            results: json!({}),
            next_steps: vec![],
            missing_fields: missing,
        })));
    }

    let campaign_name = name.ok_or_else(|| AppError::BadRequest("missing field: name".into()))?;
    let steps_val = steps_val.ok_or_else(|| AppError::BadRequest("missing field: steps".into()))?;
    let steps_arr = steps_val
        .as_array()
        .ok_or_else(|| AppError::BadRequest("steps must be an array".into()))?;

    for (i, step) in steps_arr.iter().enumerate() {
        let tn = step.get("template_name").and_then(|v| v.as_str());
        let body = step.get("body").and_then(|v| v.as_str());
        if tn.is_none() || tn.unwrap_or_default().is_empty() {
            return Ok(Json(json!(ChatActionResult {
                intent: "build_campaign".into(),
                success: false,
                message: format!("Step {} is missing 'template_name'", i + 1),
                results: json!({}),
                next_steps: vec![],
                missing_fields: vec![],
            })));
        }
        if body.is_none() || body.unwrap_or_default().is_empty() {
            return Ok(Json(json!(ChatActionResult {
                intent: "build_campaign".into(),
                success: false,
                message: format!("Step '{}' is missing 'body'", tn.unwrap_or("unknown")),
                results: json!({}),
                next_steps: vec![],
                missing_fields: vec![],
            })));
        }
    }

    // `tags.name` is varchar(100) and this value is caller-supplied: an over-long tag used to reach
    // the tag INSERT AFTER the campaign and its steps were committed, answering 500 with an orphan
    // draft behind it. Refuse before the first write (kanban t_4be4ae4c).
    let funnelswift_tag = match funnelswift_tag {
        Some(raw) => Some(crate::security::tag_name::normalize_or_validation(raw)?),
        None => None,
    };
    let funnelswift_tag = funnelswift_tag.as_deref();

    // 1. Create campaign
    let campaign = sqlx::query_scalar::<_, serde_json::Value>(&row_json_dml!(
        r#"INSERT INTO email_campaigns (id, tenant_id, name, description, status, created_by)
           VALUES ($1, $2, $3, $4, 'draft', NULL) RETURNING *"#,
    ))
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(campaign_name)
    .bind(description)
    .fetch_one(&s.db)
    .await?;

    let campaign_id_str = campaign
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let campaign_id = Uuid::parse_str(&campaign_id_str)
        .map_err(|_| AppError::BadRequest("invalid campaign id".into()))?;

    // 2. Create steps
    let mut created_steps = Vec::new();
    for (i, step) in steps_arr.iter().enumerate() {
        let tn = step
            .get("template_name")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let subj = step.get("subject").and_then(|v| v.as_str());
        let body = step.get("body").and_then(|v| v.as_str()).unwrap_or("");
        let delay = step.get("delay_days").and_then(|v| v.as_i64()).unwrap_or(0) as i32;

        let s = sqlx::query_scalar::<_, serde_json::Value>(
            &row_json_dml!(r#"INSERT INTO email_campaign_steps (id, campaign_id, step_order, template_name, subject, body, delay_days)
               VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING *"#)
        )
        .bind(Uuid::new_v4()).bind(campaign_id).bind(i as i32 + 1)
        .bind(tn).bind(subj).bind(body).bind(delay)
        .fetch_one(&s.db).await?;
        created_steps.push(s);
    }

    // 3. Handle FunnelSwift tag
    let mut tag_result: Option<serde_json::Value> = None;
    let mut funnelswift_result: Option<String> = None;

    if let Some(tag_name) = funnelswift_tag {
        let tag = sqlx::query_scalar::<_, serde_json::Value>(&row_json_dml!(
            r#"INSERT INTO tags (id, tenant_id, name, color, is_active)
               VALUES ($1, $2, $3, '#3B82F6', true)
               ON CONFLICT (tenant_id, name) DO UPDATE SET is_active = true
               RETURNING id, name"#,
        ))
        .bind(Uuid::new_v4())
        .bind(tenant_id)
        .bind(tag_name)
        .fetch_one(&s.db)
        .await?;
        tag_result = Some(tag);

        if let Some(tid_val) = tag_result
            .as_ref()
            .and_then(|t| t.get("id"))
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok())
        {
            let _ = sqlx::query(
                r#"INSERT INTO email_campaign_triggers (id, campaign_id, tag_id, trigger_type)
                   VALUES ($1, $2, $3, 'tag_assigned')
                   ON CONFLICT (campaign_id, tag_id) DO NOTHING"#,
            )
            .bind(Uuid::new_v4())
            .bind(campaign_id)
            .bind(tid_val)
            .execute(&s.db)
            .await;
        }

        if funnelswift_sync {
            match sync_tag_to_funnelswift_internal(&s.db, tenant_id, tag_name, "create").await {
                Ok(msg) => funnelswift_result = Some(msg),
                Err(e) => funnelswift_result = Some(format!("Failed: {}", e)),
            }
        }
    }

    // 4. Auto-activate
    let _ = sqlx::query(
        r#"UPDATE email_campaigns SET status = 'active', updated_at = NOW()
           WHERE id = $1 AND status = 'draft'"#,
    )
    .bind(campaign_id)
    .execute(&s.db)
    .await;

    let step_summary: Vec<String> = created_steps
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let tn = s
                .get("template_name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let subj = s
                .get("subject")
                .and_then(|v| v.as_str())
                .unwrap_or("(no subject)");
            let delay = s.get("delay_days").and_then(|v| v.as_i64()).unwrap_or(0);
            format!("  {}. {} — '{}' — {} day(s) delay", i + 1, tn, subj, delay)
        })
        .collect();

    let tag_msg = match (funnelswift_tag, &funnelswift_result) {
        (Some(tn), Some(res)) => format!("\n\nTag '{}': {}", tn, res),
        (Some(tn), None) => format!(
            "\n\nTag '{}': created locally (FunnelSwift sync not configured)",
            tn
        ),
        (None, _) => String::new(),
    };

    Ok(Json(json!(ChatActionResult {
        intent: "build_campaign".into(),
        success: true,
        message: format!(
            "Campaign '{}' built and activated!\n\nSteps:\n{}{}",
            campaign_name,
            step_summary.join("\n"),
            tag_msg
        ),
        results: json!({
            "campaign": campaign,
            "steps": created_steps,
            "tag": tag_result,
            "funnelswift_sync": funnelswift_result,
        }),
        next_steps: vec![
            StepPrompt {
                step: "Add contacts".into(),
                description: format!(
                    "Campaign auto-starts when contacts get tag '{}'",
                    funnelswift_tag.unwrap_or("the linked tag")
                )
            },
            StepPrompt {
                step: "FunnelSwift captures".into(),
                description: "Leads captured in FunnelSwift with matching tag auto-enroll".into()
            },
        ],
        missing_fields: vec![],
    })))
}

// ── Handler: sync_funnelswift_tag ──

async fn handle_sync_funnelswift_tag(
    s: &AppState,
    tenant_id: Uuid,
    params: serde_json::Value,
) -> ApiResult<impl IntoResponse> {
    let tag_name = params.get("tag_name").and_then(|v| v.as_str());
    let action = params.get("action").and_then(|v| v.as_str());

    let mut missing = Vec::new();
    if tag_name.is_none() {
        missing.push(FieldRequest {
            field: "tag_name".into(),
            label: "Tag name to sync".into(),
            field_type: "text".into(),
            required: true,
            options: None,
        });
    }
    if action.is_none() || !["create", "delete"].contains(&action.unwrap_or("")) {
        missing.push(FieldRequest {
            field: "action".into(),
            label: "Sync action (create/delete)".into(),
            field_type: "select".into(),
            required: true,
            options: Some(vec!["create".into(), "delete".into()]),
        });
    }

    if !missing.is_empty() {
        return Ok(Json(json!(ChatActionResult {
            intent: "sync_funnelswift_tag".into(),
            success: false,
            message: "Missing required fields:".into(),
            results: json!({}),
            next_steps: vec![],
            missing_fields: missing,
        })));
    }

    let tag = tag_name.ok_or_else(|| AppError::BadRequest("missing field: tag_name".into()))?;
    let act = action.ok_or_else(|| AppError::BadRequest("missing field: action".into()))?;

    match sync_tag_to_funnelswift_internal(&s.db, tenant_id, tag, act).await {
        Ok(msg) => Ok(Json(json!(ChatActionResult {
            intent: "sync_funnelswift_tag".into(),
            success: true,
            message: format!("Tag '{}' {} synced to FunnelSwift: {}", tag, act, msg),
            results: json!({"tag_name": tag, "action": act, "status": "synced"}),
            next_steps: vec![],
            missing_fields: vec![],
        }))),
        Err(e) => Ok(Json(json!(ChatActionResult {
            intent: "sync_funnelswift_tag".into(),
            success: false,
            message: format!("Failed to sync tag '{}': {}", tag, e),
            results: json!({"tag_name": tag, "action": act, "status": "failed"}),
            next_steps: vec![StepPrompt {
                step: "Connect FunnelSwift".into(),
                description:
                    "Go to Settings > Integrations > FunnelSwift to add your API key and URL".into(),
            }],
            missing_fields: vec![],
        }))),
    }
}

// ── Internal FunnelSwift tag sync helper ──

async fn sync_tag_to_funnelswift_internal(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    tag_name: &str,
    action: &str,
) -> Result<String, String> {
    use crate::native_apps::connectors::funnelswift;

    // PER-TAG TOGGLE (kanban t_95b5125d): the same decision the console's sync honours, so the
    // operator door cannot push a tag the workspace switched off.
    if !crate::growth::capture::tag_sync_allowed(db, tenant_id, "funnelswift", tag_name).await {
        return Ok("skipped: this tag is switched off for FunnelSwift".into());
    }

    let creds: Option<serde_json::Value> =
        sqlx::query_scalar("SELECT integration_config->'funnelswift' FROM tenants WHERE id = $1")
            .bind(tenant_id)
            .fetch_optional(db)
            .await
            .map_err(|e| format!("DB error: {}", e))?
            .flatten();

    let credentials = match creds {
        Some(c) if c.is_object() && !c.as_object().map(|o| o.is_empty()).unwrap_or(true) => c,
        _ => {
            let _ = sqlx::query(
                r#"INSERT INTO tag_sync_log (id, tenant_id, source, target, tag_name, action, status, error_message)
                   VALUES ($1, $2, 'crm-swift', 'funnelswift', $3, $4, 'failed', 'No FunnelSwift integration configured')"#
            )
            .bind(Uuid::new_v4()).bind(tenant_id).bind(tag_name).bind(action)
            .execute(db).await;
            return Err("FunnelSwift not connected — go to Settings > Integrations to connect your FunnelSwift API key".into());
        }
    };

    match action {
        "create" => {
            let payload = serde_json::json!({ "name": tag_name, "color": "#3B82F6" });
            match funnelswift::push_entity(&credentials, "tag", &payload).await {
                Ok(_) => {
                    let _ = sqlx::query(
                        r#"INSERT INTO tag_sync_log (id, tenant_id, source, target, tag_name, action, status, synced_at)
                           VALUES ($1, $2, 'crm-swift', 'funnelswift', $3, $4, 'synced', NOW())"#
                    )
                    .bind(Uuid::new_v4()).bind(tenant_id).bind(tag_name).bind(action)
                    .execute(db).await;
                    Ok("Synced successfully".into())
                }
                Err(e) => {
                    let _ = sqlx::query(
                        r#"INSERT INTO tag_sync_log (id, tenant_id, source, target, tag_name, action, status, error_message)
                           VALUES ($1, $2, 'crm-swift', 'funnelswift', $3, $4, 'failed', $5)"#
                    )
                    .bind(Uuid::new_v4()).bind(tenant_id).bind(tag_name).bind(action).bind(&e)
                    .execute(db).await;
                    Err(format!("FunnelSwift API error: {}", e))
                }
            }
        }
        "delete" => {
            let _ = sqlx::query(
                r#"INSERT INTO tag_sync_log (id, tenant_id, source, target, tag_name, action, status, synced_at)
                   VALUES ($1, $2, 'crm-swift', 'funnelswift', $3, $4, 'synced', NOW())"#
            )
            .bind(Uuid::new_v4()).bind(tenant_id).bind(tag_name).bind(action)
            .execute(db).await;
            Ok("Delete logged (FunnelSwift delete via webhook)".into())
        }
        _ => Err(format!("Unknown sync action: {}", action)),
    }
}

// ═══════════════════════════════════════════════════════════════════
// Legacy API admin handlers — impersonation, health check, admin CRUD
// ═══════════════════════════════════════════════════════════════════

/// GET /api/admin/health — simple health check (no auth)
pub async fn health_check(State(s): State<AppState>) -> ApiResult<impl IntoResponse> {
    let db_ok = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&s.db)
        .await
        .is_ok();

    Ok(Json(json!({
        "status": if db_ok { "healthy" } else { "degraded" },
        "database": if db_ok { "connected" } else { "error" },
        "service": "crm-swift"
    })))
}

/// Platform authority is resolved from the database by token subject (`crate::auth::platform_admin`),
/// never from `Claims.role`: that claim is ACCOUNT-scoped ("Role within their account") and every
/// registration path writes `owner` for the first user of a tenant — 38 of 47 production users on
/// 2026-09-22. The handlers below assert it individually ON TOP of the router-level gate in
/// `super::router`, so a surface that is ever mounted outside that router cannot ship open.

/// POST /api/admin/impersonate — create a JWT for a different tenant (agency_admin only)
pub async fn impersonate(
    Extension(c): Extension<Claims>,
    State(s): State<AppState>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub).await?;

    let target_tenant_id = req
        .get("tenant_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::BadRequest("tenant_id is required".into()))?;

    // `aid` is copied straight into the token below, so an id that names no workspace would mint a
    // credential that is refused on every route (t_524bfbb9). Refuse at the mint site, with the
    // real reason, instead of handing back a dead token the caller cannot diagnose.
    if !crate::auth::middleware::workspace_exists(&s.db, target_tenant_id).await? {
        return Err(AppError::NotFound("Workspace not found".to_string()));
    }

    use crate::auth::middleware;
    let now = chrono::Utc::now().timestamp() as usize;
    let imp_claims = Claims {
        sub: c.sub.clone(),
        aid: target_tenant_id.to_string(),
        role: "impersonated".to_string(),
        exp: now + 900, // 15 minutes
        iat: now,
        aud: None,
        iss: None,
        wsid: None,
    };

    let token = middleware::create_access_token(&imp_claims, &s.config.jwt_secret)?;

    Ok(Json(json!({
        "impersonation_token": token,
        "expires_in": 900,
        "token_type": "Bearer",
        "message": "Full tenant switch"
    })))
}

/// POST /api/admin/stop-impersonation — instruction to restore admin token
pub async fn stop_impersonation(Extension(_c): Extension<Claims>) -> ApiResult<impl IntoResponse> {
    Ok(Json(json!({
        "status": "impersonation_stopped",
        "note": "Drop impersonation token and restore original admin token"
    })))
}

/// GET /api/admin/portfolio-companies — list ALL portfolio companies (agency_admin)
pub async fn list_all_portfolio_companies(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub).await?;

    #[derive(sqlx::FromRow, serde::Serialize)]
    struct PortfolioRow {
        id: Uuid,
        tenant_id: Option<Uuid>,
        /// The company's OWN CoreSwift account. `tenant_id` above is the OWNER's account (every
        /// portfolio row shares it), so impersonation must use this one — the owner's own companies
        /// live in their own accounts and that is the account to open.
        account_tenant_id: Option<Uuid>,
        account_name: Option<String>,
        user_count: i64,
        name: String,
        slug: Option<String>,
        email: Option<String>,
        description: Option<String>,
        is_active: bool,
        created_at: chrono::DateTime<chrono::Utc>,
        /// The plan the company's OWN account is seated on (`tenant_plans` active row), by NAME.
        /// `None` when the company has no account yet or holds no seated plan — the console prints
        /// a dash rather than inventing a tier. Measured 2026-12-07: every portfolio company's
        /// account is seated on Agency, but the operator's list showed no plan at all, so "what is
        /// this company on?" needed a click into its own billing screen.
        plan: Option<String>,
    }

    let companies = sqlx::query_as::<_, PortfolioRow>(
        r#"SELECT p.id, p.tenant_id, p.account_tenant_id,
                  t.name AS account_name,
                  (SELECT COUNT(*) FROM users u WHERE u.tenant_id = p.account_tenant_id) AS user_count,
                  p.name, p.slug, p.email, p.description, p.is_active, p.created_at,
                  (SELECT pl.name FROM tenant_plans tp
                     JOIN plans pl ON pl.id = tp.plan_id
                    WHERE tp.tenant_id = p.account_tenant_id AND tp.status = 'active'
                    ORDER BY tp.created_at DESC LIMIT 1) AS plan
             FROM portfolio_companies p
             LEFT JOIN tenants t ON t.id = p.account_tenant_id
            ORDER BY p.name ASC"#,
    )
    .fetch_all(&s.db)
    .await?;

    Ok(Json(json!({ "portfolio_companies": companies })))
}

/// A decode miss on the tenants panel used to be invisible: the cell just rendered empty and
/// nothing was logged (SILENT). Keep the fallback - the panel must still render - but say why.
fn warn_decode(col: &'static str, e: &sqlx::Error) {
    tracing::warn!(column = col, error = %e, "admin tenants: column did not decode");
}

/// GET /api/admin/tenants — list ALL tenants (agency_admin)
///
/// Deliberate test workspaces (`tenants.probe_harness IS NOT NULL`) are LEFT OUT unless the caller
/// asks for them with `include_probe=1`. Measured 2026-11-30: the console-boot gate's own fixture
/// (`verify-fixture-<nonce>` — the account that proves a signed-in console paints) is the NEWEST
/// tenant row, so it opened the operator's tenants screen as the first workspace in the list. That
/// is the exact false positive this fleet keeps paying for: a test account left behind shows up in
/// tenant lists and counts, and the operator asks "who is this?". The row stays (the gate needs it);
/// only the operator's default view stops presenting it as a customer.
pub async fn list_all_tenants(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(p): Query<Value>,
) -> ApiResult<impl IntoResponse> {
    crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub).await?;

    let include_probe = matches!(
        p.get("include_probe").and_then(|v| v.as_str()),
        Some("1") | Some("true")
    );

    use sqlx::Row;
    // id / created_at are cast to ::text on purpose (they are decoded as &str below), which is
    // why neither is a uuid/timestamptz decode: with the cast in place sqlx receives TEXT.
    //
    // The owner read (kanban t_25836872): it used to be a hard `u.role = 'owner'` filter, and
    // `role` cannot be the whole vocabulary — the live row set is `owner`, `agency_admin`,
    // `business_user`, `user` and `user_role` itself carries seven labels, so that filter named
    // only 5 of the 16 live workspaces and 11 arrived at the operator's console with no owner at
    // all. The roles that MEAN "this workspace's owner, or a platform operator" are the four
    // `crate::auth::middleware::is_account_admin` lists, plus the two `_admin` labels this app's
    // `user_role` enum carries; anything else falls back to the EARLIEST member, so a workspace is
    // named whenever it has any user row at all. `u.created_at, u.id` make the pick deterministic
    // (a workspace can hold several equally-ranked members).
    //
    // NULL keeps its meaning: a workspace with no user row (a portfolio / copy row) is genuinely
    // unidentified, and the console says so rather than showing a bare dash.
    //
    // `role::text` is cast explicitly: the column is TEXT today (default `'user'::user_role`), and
    // the cast keeps the literal list from ever being resolved against the enum, which would fail
    // the WHOLE read rather than one row.
    // The PLAN of each workspace travels WITH the row (2026-12-04). Until now the list carried no
    // tier at all and the console filled its Plan column with one read per row
    // (`GET /admin/tenants/:id/entitlements`), so an eight-workspace list made nine requests and the
    // column sat on a `…` placeholder until the last one landed — and a single failed read left an
    // account's tier unknown on a screen whose whole job is showing it. The tier is now resolved for
    // every row in ONE read, from the same `tenant_plans`+`plans` pair and the same
    // `('active','trialing')` filter the entitlements door uses, so the list and the per-tenant card
    // cannot disagree. `no_plan` is true only when the workspace has no such row at all — the
    // every-module-granted arm — which is NAMED as such rather than borrowing the free tier's name.
    let rows = sqlx::query(
        r#"SELECT t.id::text, t.name, t.slug, (SELECT u.email FROM users u WHERE u.tenant_id = t.id ORDER BY CASE WHEN u.role::text IN ('owner', 'account_owner', 'admin', 'agency_admin', 'company_admin', 'client_admin') THEN 0 ELSE 1 END, u.created_at ASC, u.id ASC LIMIT 1) AS owner_email, t.is_active, t.created_at::text as created_at, pj.plan_name, pj.plan_slug, pj.plan_status, (pj.tp_id IS NULL) AS no_plan FROM tenants t LEFT JOIN LATERAL (SELECT tp.id AS tp_id, p.name AS plan_name, p.slug AS plan_slug, tp.status::text AS plan_status FROM tenant_plans tp JOIN plans p ON p.id = tp.plan_id WHERE tp.tenant_id = t.id AND tp.status IN ('active', 'trialing') ORDER BY tp.created_at DESC NULLS LAST, tp.id DESC LIMIT 1) pj ON TRUE WHERE ($1::bool OR t.probe_harness IS NULL) ORDER BY t.created_at DESC"#,
    )
    .bind(include_probe)
    .fetch_all(&s.db)
    .await?;

    let tenants: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            // `tenants.is_active` is NULLABLE (boolean, default true, 0 NULLs live) while this read
            // decoded it as a plain `bool` and fell back to `true`: a NULL tenant was therefore
            // reported to the admin console as ACTIVE - an invented answer rather than an error,
            // and the silent half of the class fixed for `contacts.is_active` on t_97b46a98.
            // Decode honestly (Option<bool>, the t_31ae74fa convention): a NULL is unknown and
            // travels as JSON null, and it is logged once so the state is observable.
            let is_active_raw = r.try_get::<Option<bool>, _>("is_active");
            if let Err(e) = &is_active_raw {
                warn_decode("is_active", e);
            }
            if matches!(&is_active_raw, Ok(None)) {
                tracing::warn!(
                    tenant_id = %r.try_get::<&str, _>("id").unwrap_or(""),
                    "admin tenants: tenants.is_active is NULL - reporting unknown, not active (t_ab7492c4)"
                );
            }
            let is_active: Option<bool> = is_active_raw.ok().flatten();
            // ONE subquery answers both spellings: `email` is the field this endpoint has always
            // carried (the console's Owner column and the tenants screen read it), and `owner_email`
            // is the fleet-wide spelling FunnelSwift / missedcallrespondr / WorkflowSwift / ADASwift
            // now use, so a single operator tool can read all the app lists. Same value, same
            // Option<String>, so the two can never disagree (t_25836872).
            let owner_email: Option<String> = r
                .try_get::<Option<String>, _>("owner_email")
                .map_err(|e| warn_decode("owner_email", &e))
                .ok()
                .flatten();
            // The tier the LATERAL join resolved. A decode failure leaves the plan unreported (null)
            // rather than inventing one — the console then says "none assigned", never a made-up tier.
            let plan_name: Option<String> = r
                .try_get::<Option<String>, _>("plan_name")
                .map_err(|e| warn_decode("plan_name", &e))
                .ok()
                .flatten();
            let plan_slug: Option<String> = r
                .try_get::<Option<String>, _>("plan_slug")
                .map_err(|e| warn_decode("plan_slug", &e))
                .ok()
                .flatten();
            let plan_status: Option<String> = r
                .try_get::<Option<String>, _>("plan_status")
                .ok()
                .flatten();
            let no_plan: bool = r
                .try_get::<bool, _>("no_plan")
                .map_err(|e| warn_decode("no_plan", &e))
                .unwrap_or(false);
            json!({
                "id": r.try_get::<&str,_>("id")
                    .map_err(|e| warn_decode("id", &e)).unwrap_or(""),
                "name": r.try_get::<Option<String>,_>("name")
                    .map_err(|e| warn_decode("name", &e)).ok().flatten(),
                "slug": r.try_get::<Option<String>,_>("slug")
                    .map_err(|e| warn_decode("slug", &e)).ok().flatten(),
                "email": owner_email.clone(),
                "owner_email": owner_email,
                "is_active": is_active,
                "created_at": r.try_get::<&str,_>("created_at")
                    .map_err(|e| warn_decode("created_at", &e)).unwrap_or(""),
                "plan": if plan_slug.is_some() || plan_name.is_some() {
                    json!({ "slug": plan_slug, "name": plan_name, "status": plan_status })
                } else {
                    serde_json::Value::Null
                },
                "no_plan": no_plan,
            })
        })
        .collect();

    Ok(Json(json!({ "tenants": tenants })))
}

/// GET /api/admin/users — list users across every tenant (platform admin only).
///
/// The admin shell's "Users" tab has always called `GET /api/users`, which no router ever
/// registered (404) — so the tab could only ever render its own error text. Platform staff list
/// tenants here already, so the honest home for the same view of people is under /api/admin,
/// behind the platform-admin gate that router applies to every route it owns.
///
/// `role` and the two uuid/timestamp columns are cast to ::text so sqlx receives TEXT and the
/// enum/timestamp decoders never enter the picture (the same reasoning as list_all_tenants).
pub async fn list_all_users(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(p): Query<Value>,
) -> ApiResult<impl IntoResponse> {
    crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub).await?;

    let (page, per_page) = validate_pagination(
        p.get("page").and_then(|v| v.as_i64()),
        p.get("per_page").and_then(|v| v.as_i64()),
    );
    let offset = (page - 1) * per_page;

    // ── SEARCH (2026-11-25) ─────────────────────────────────────────────────────────────────
    // This screen asked for one fixed page of 50 rows and offered no way to look past it, so on
    // a platform with hundreds of people a specific person was unreachable unless they happened
    // to sit on that page — the same complaint that split portfolio companies out of this list
    // ("if I have a hundred users or even a thousand users I have to go through all those to
    // find..."). `q` matches a person's name, their email or their workspace's name; the count
    // returned beside it is the FILTERED total, so the panel can say what it is showing.
    let q: Option<String> = p
        .get("q")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(100).collect());

    #[derive(sqlx::FromRow, serde::Serialize)]
    struct AdminUserRow {
        id: String,
        tenant_id: String,
        tenant_name: Option<String>,
        name: String,
        email: String,
        role: String,
        is_active: bool,
        is_platform_admin: bool,
        created_at: String,
        /// true when this person belongs to a PORTFOLIO company rather than a customer.
        is_portfolio: bool,
        /// true when this person's workspace is a DELIBERATE TEST workspace
        /// (`tenants.probe_harness IS NOT NULL`). The Tenants tab has hidden those from the
        /// operator's customer list since 2026-11-30 (list_all_tenants, same file); this list
        /// still drew them, so a console-boot fixture (`verify-fixture-<nonce>`) appeared here
        /// as a real "owner" of a real company. The server is the only place that knows the
        /// truth — the console used to guess from the ADDRESS SHAPE, which both badged real
        /// people whose address looks probe-ish and could miss a probe with a plain address.
        is_probe: bool,
        /// The plan this person's WORKSPACE is on, resolved the way the till resolves it: the
        /// workspace's own `tenant_plans` row with status `active`, newest period first. `None`
        /// when the workspace carries no plan row at all (entitlements then grant every key, so
        /// "no plan" is a real state, never something to print as a guessed "Free").
        plan_slug: Option<String>,
        plan_name: Option<String>,
        /// true when the credentials/password mail for this seat never went out
        /// (`users.password_undelivered`, latched by signup, a team invite and the portfolio mint).
        /// The seat is real either way — the person simply has no password — so the operator's list
        /// has to say so instead of drawing an ordinary row and leaving the owner to discover it
        /// when the teammate says they cannot sign in. `Send reset` beside it is the working
        /// remedy (POST /api/auth/forgot-password).
        password_undelivered: bool,
    }

    // ── PORTFOLIO IS NOT A CUSTOMER LIST (David, 2026-11-21) ──────────────────────────────────
    // The owner's own companies were mixed into this list, so finding one meant scrolling past every
    // customer: "if I have a hundred users or even a thousand users I have to go through all those to
    // find my portfolio accounts". They are a separate population and belong on the Portfolio screen,
    // which now offers impersonation directly. Default: customers only. `?include_portfolio=true`
    // brings them back for anyone who wants the whole platform in one table, and every row says which
    // it is so the two can never be confused again.
    let include_portfolio = p
        .get("include_portfolio")
        .and_then(|v| {
            v.as_bool().or_else(|| {
                v.as_str()
                    .map(|s| s == "1" || s.eq_ignore_ascii_case("true"))
            })
        })
        .unwrap_or(false);

    // ── PROBE SEATS ARE NOT PEOPLE (2026-11-30) ───────────────────────────────────────────────
    // Same doctrine as the workspace list beside it (`list_all_tenants`): a deliberate test
    // workspace (`tenants.probe_harness IS NOT NULL`) must not be presented as a customer, and
    // the SERVER holds that truth. Default hides them; `?include_probe=1` brings them back for
    // whoever needs to see the harness rows. Nothing is deleted — the fixture stays for the gate
    // that owns it; only the operator's default view stops calling it a person.
    let include_probe = p
        .get("include_probe")
        .and_then(|v| {
            v.as_bool().or_else(|| {
                v.as_str()
                    .map(|s| s == "1" || s.eq_ignore_ascii_case("true"))
            })
        })
        .unwrap_or(false);

    let users = sqlx::query_as::<_, AdminUserRow>(
        r#"SELECT u.id::text AS id, u.tenant_id::text AS tenant_id, t.name AS tenant_name,
                  u.name, u.email, u.role::text AS role, u.is_active, u.is_platform_admin,
                  u.created_at::text AS created_at,
                  EXISTS (SELECT 1 FROM portfolio_companies pc WHERE pc.account_tenant_id = u.tenant_id) AS is_portfolio,
                  EXISTS (SELECT 1 FROM tenants pt WHERE pt.id = u.tenant_id AND pt.probe_harness IS NOT NULL) AS is_probe,
                  pl.slug AS plan_slug, pl.name AS plan_name,
                  COALESCE(u.password_undelivered, false) AS password_undelivered
           FROM users u
           LEFT JOIN tenants t ON t.id = u.tenant_id
           -- THE PLAN THE WORKSPACE IS ON. An operator reading this list could not tell which
           -- plan a customer was paying for without opening Billing & Plans and picking the
           -- workspace one at a time. One row per workspace is the ACTIVE plan, newest period
           -- first — the same fact the till and the entitlements read.
           LEFT JOIN LATERAL (
               SELECT p.slug, p.name
                 FROM tenant_plans tp
                 JOIN plans p ON p.id = tp.plan_id
                WHERE tp.tenant_id = u.tenant_id AND tp.status = 'active'
                ORDER BY tp.current_period_starts_at DESC
                LIMIT 1
           ) pl ON TRUE
           WHERE ($3 OR NOT EXISTS (SELECT 1 FROM portfolio_companies pc WHERE pc.account_tenant_id = u.tenant_id))
             AND ($5 OR NOT EXISTS (SELECT 1 FROM tenants pt WHERE pt.id = u.tenant_id AND pt.probe_harness IS NOT NULL))
             AND ($4::text IS NULL
                  OR u.name ILIKE '%' || $4 || '%'
                  OR u.email ILIKE '%' || $4 || '%'
                  OR COALESCE(t.name, '') ILIKE '%' || $4 || '%')
           ORDER BY u.created_at DESC
           LIMIT $1 OFFSET $2"#,
    )
    .bind(per_page)
    .bind(offset)
    .bind(include_portfolio)
    .bind(q.clone())
    .bind(include_probe)
    .fetch_all(&s.db)
    .await?;

    let total: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM users u
            LEFT JOIN tenants t ON t.id = u.tenant_id
            WHERE ($1 OR NOT EXISTS (SELECT 1 FROM portfolio_companies pc WHERE pc.account_tenant_id = u.tenant_id))
              AND ($3 OR NOT EXISTS (SELECT 1 FROM tenants pt WHERE pt.id = u.tenant_id AND pt.probe_harness IS NOT NULL))
              AND ($2::text IS NULL
                   OR u.name ILIKE '%' || $2 || '%'
                   OR u.email ILIKE '%' || $2 || '%'
                   OR COALESCE(t.name, '') ILIKE '%' || $2 || '%')"#,
    )
    .bind(include_portfolio)
    .bind(q.clone())
    .bind(include_probe)
    .fetch_one(&s.db)
    .await?;

    Ok(Json(json!({
        "users": users,
        "count": total,
        "page": page,
        "per_page": per_page,
        "q": q,
        "include_probe": include_probe,
    })))
}

/// DELETE /api/admin/users/{id} — remove a person from the platform for good.
///
/// THE RULE (fleet-wide, David 2026-11-26): an action that removes a person from the UI must remove
/// the row from the database. This app could not delete a user at all — an operator could take
/// someone out of a routing pool (`round_robin_members`) and the account row survived forever, so
/// "deleted" was never true. ADASwift's `remove_member`, MissedCall's `delete_contact` and
/// FunnelSwift's `delete_tenant_user` all hard-delete; this is CoreSwift's door.
///
/// All 29 foreign keys that reference `users` are `SET NULL` or `CASCADE` (measured on the live
/// schema 2026-11-26 — there is no `NO ACTION` FK), so one `DELETE FROM users` needs no manual
/// unpicking: history survives and its owner column clears to NULL. Do not add clean-up deletes.
///
/// Refusals, each with its own sentence: yourself (400), the workspace's owner (403), the last
/// remaining admin of a workspace (400 — "promote someone else first"), a portfolio company's own
/// login (403). Unknown id → 404, never 403, so the door cannot confirm that a stranger's row exists.
///
/// The delete and its audit row commit TOGETHER: if the trail cannot be written the person is not
/// removed, so "deleted with no record of who did it" is impossible.
pub async fn delete_user(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub).await?;

    let actor = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    if actor == id {
        return Err(AppError::BadRequest(
            "you cannot delete the account you are signed in as".to_string(),
        ));
    }

    #[derive(sqlx::FromRow)]
    struct Target {
        tenant_id: Uuid,
        role: String,
        is_active: bool,
        tenant_name: String,
        tenant_slug: String,
    }

    let target: Option<Target> = sqlx::query_as(
        r#"SELECT u.tenant_id, u.role::text AS role, u.is_active,
                  COALESCE(t.name, '') AS tenant_name, COALESCE(t.slug, '') AS tenant_slug
             FROM users u
             LEFT JOIN tenants t ON t.id = u.tenant_id
            WHERE u.id = $1"#,
    )
    .bind(id)
    .fetch_optional(&s.db)
    .await?;

    let t = target.ok_or_else(|| AppError::NotFound(format!("User {id} not found")))?;

    // A workspace's owner is not removable from a platform list: that is a lockout of the account,
    // and ownership has to be transferred first (the refusal says so).
    if t.role == "owner" {
        return Err(AppError::ForbiddenReason(
            "that is the workspace's owner — transfer ownership to someone else first".to_string(),
        ));
    }

    // The owner's own companies are never removed from anywhere in this app; their login is the one
    // account on the platform a delete must not reach (the registry the portfolio sync writes is the
    // authority — not a hand-written name list).
    match crate::tenant_purge::portfolio_registry_hit(
        &s.db,
        t.tenant_id,
        &t.tenant_name,
        &t.tenant_slug,
    )
    .await
    {
        Ok(Some(company)) => {
            return Err(AppError::ForbiddenReason(format!(
                "refusing to delete the login of portfolio company '{company}'"
            )))
        }
        Ok(None) => {}
        // An UNKNOWN answer from the authority is a refusal, never a licence to delete.
        Err(e) => return Err(e),
    }

    // A workspace must never be left with nobody who can administer it. `is_account_admin` is the
    // app's ONE role vocabulary; the SQL below compares against the same four spellings as text, so
    // the Rust check and the count cannot disagree.
    if t.is_active && crate::auth::middleware::is_account_admin(&t.role) {
        let others: i64 = sqlx::query_scalar(
            r#"SELECT COUNT(*) FROM users
                WHERE tenant_id = $1 AND id <> $2 AND is_active
                  AND role::text IN ('owner','account_owner','admin','agency_admin')"#,
        )
        .bind(t.tenant_id)
        .bind(id)
        .fetch_one(&s.db)
        .await?;
        if others == 0 {
            return Err(AppError::BadRequest(
                "that is the workspace's only admin — promote someone else first".to_string(),
            ));
        }
    }

    let mut tx = s.db.begin().await.map_err(AppError::Database)?;
    let removed = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if removed == 0 {
        // The row went between the read and the write: answer 404, not a claim of success. Dropping
        // `tx` rolls the transaction back.
        return Err(AppError::NotFound(format!("User {id} not found")));
    }
    // The actor is recorded on the row; the target's personal data is NOT copied into the trail
    // (entity_id names the person who went, which is the whole record needed).
    crate::audit::logger::log_event_tx(
        &mut tx,
        t.tenant_id,
        Some(actor),
        "user.delete",
        "user",
        Some(id),
        None,
        None,
    )
    .await?;
    tx.commit().await.map_err(AppError::Database)?;

    Ok(Json(json!({ "deleted": true, "id": id.to_string() })))
}

/// POST /api/admin/portfolio-sync — the console's "Sync New Company": give a company a REAL account.
///
/// Two defects lived in this door (kanban t_d4d15d4c), both measured live while Xride Drivers had to
/// be converted through the public signup instead:
///
///   1. **The generated password was thrown away.** The handler argon2-hashed a password into
///      `users.password_hash` and returned ids only, so nothing ever sent it: every account this
///      door minted was a login nobody could use. It now sends the ONE credentials mail
///      (`auth::signup::send_credentials_email`, the same call `register` and `team::mint_member`
///      make) after the commit, latches `users.password_undelivered` when that send fails, and
///      REPORTS `credentials_emailed` so the panel can stop promising an inbox that stays empty.
///   2. **An existing portfolio RECORD could never become an account.** The old idempotency arm read
///      "a row with this id exists" as "this company has an account" and only refreshed
///      name/email/description — so the button on a row created through `POST /api/portfolio` minted
///      nothing, ever. A row is account-less when neither `settings.account_tenant_id` names a live
///      tenant NOR its slug names a `tenants.slug`; such a row is CONVERTED (mint + link), and a row
///      that DOES have an account keeps the refresh arm (a repeat push from another app stays
///      idempotent).
///
/// Three further drifts went with them, because a minted account has to be the account the rest of
/// the app already recognises:
///   * the owner is `role='owner'` — the role `auth::signup` writes for the first user of a
///     workspace. `company_admin` is a legal `user_role`, but the tenant shell and the tenant routes
///     test `owner | admin` (team invites, tenant settings, private-email admin), so a
///     `company_admin` owner could sign in and then be refused on its own workspace's controls;
///   * the portfolio row is written under the OPERATOR's tenant (`Claims.aid`) with the account named
///     in `settings.account_tenant_id` — the shape the row set already has (Giraudy / SwiftImpact /
///     ZaarHub / Xride all sit under the operator's portfolio page). The old arm wrote the NEW tenant
///     into `tenant_id`, which put the company in its own portfolio page and then reported the
///     operator's OWN tenant as the company's account id;
///   * the workspace is flagged `is_portfolio`, so the panel's bulk retire and `tenant_purge` refuse
///     it (a portfolio account is never deleted). A named `plan_slug` seats that tier at mint; with
///     no tier named the mint seats the TOP active plan, because a portfolio row is an owner
///     workspace and an owner row carries the top plan in every app (David's rule).
///
/// Idempotency WITHOUT an id: the console's button posts no sync id, and a fresh uuid per press is
/// what let two presses mint two accounts. The company's own slug (or its exact name) is the key —
/// the same test the account arm uses — so a second press finds the row it made the first time.
pub async fn cross_app_sync(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let name = req
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Company")
        .to_string();
    // ── Address boundary (kanban t_9252c512) ────────────────────────────────────────────────
    // Normalise + validate BEFORE any SELECT or INSERT below. This is the cross-app sync that mints
    // a tenant owner; a value that is not an address must never become a login identity, whatever
    // the caller sends.
    let email = email_addr::normalize(req.get("email").and_then(|v| v.as_str()).unwrap_or(""))
        .map_err(AppError::Validation)?;
    let description = req
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    // ── The tier to seat at mint (optional) ─────────────────────────────────────────────────────
    // Resolved BEFORE any write: an unknown or not-on-sale slug must refuse naming the plan, never
    // mint a workspace first and then fail. `plan_for_write` is the app's ONE plan validator, so a
    // tier this door can seat is exactly a tier `PUT /api/admin/tenants/:id/plan` can seat.
    let requested_plan: Option<String> = req
        .get("plan_slug")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let chosen_plan = match requested_plan.as_deref() {
        Some(slug) => Some(crate::billing::lines::plan_for_write(&s.db, Some(slug), None).await?),
        None => None,
    };
    // An owner/portfolio row carries the TOP plan in every app (David's standing rule). This door
    // always writes `is_portfolio = true`, so naming no tier seats the highest-priced ACTIVE plan —
    // not the self-serve default. A tier the caller names is honoured exactly as before; a platform
    // with no active plan still falls back to the default seat rather than failing the mint.
    let top_plan = if chosen_plan.is_none() {
        crate::billing::top_active_plan(&s.db).await?
    } else {
        None
    };
    let seated_plan_slug = chosen_plan
        .as_ref()
        .map(|p| p.slug.clone())
        .or_else(|| top_plan.as_ref().map(|(_, slug)| slug.clone()))
        .unwrap_or_else(|| crate::billing::DEFAULT_PLAN_SLUG.to_string());

    // The operator's own tenant — where the portfolio LISTING lives (see the doc above).
    let portfolio_tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    // ── Which company is this push about? ───────────────────────────────────────────────────────
    // A sister-app push carries its own sync `id`; the console's button carries none, so the company
    // is resolved by slug/name. The account behind the row is `settings.account_tenant_id` when that
    // names a live tenant, else the tenant whose slug the row carries — the same test the row set
    // shows (giraudy-capital / swiftimpact-solutions / zaarhub each have a tenant).
    #[derive(sqlx::FromRow)]
    struct ExistingRow {
        id: Uuid,
        slug: String,
        account_tenant_id: Option<Uuid>,
    }

    let requested_id = req
        .get("id")
        .and_then(|v| v.as_str())
        .and_then(|v| Uuid::parse_str(v).ok());
    let derived_slug = company_slug(&name);

    // The row-plus-account projection, written ONCE. It is a macro rather than a `const` so the two
    // statements below can be assembled at COMPILE time (`concat!`), which is the fleet's sanctioned
    // shape for a shared statement head (gate rule 5d: a query must not be BUILT at run time). The
    // emitted SQL text is byte-identical to the previous `format!("{ROW_SQL} WHERE …")` — see
    // /opt/swift/audits/t_8457bfef/static-sql-identity.py, which proves it.
    macro_rules! row_sql {
        () => {
            r#"-- The company row plus the account behind it, if any.
           SELECT pc.id, pc.slug,
                  COALESCE(
                    (SELECT t.id FROM tenants t WHERE t.id::text = pc.settings->>'account_tenant_id'),
                    (SELECT t.id FROM tenants t WHERE t.slug = pc.slug)
                  ) AS account_tenant_id
             FROM portfolio_companies pc"#
        };
    }

    let existing_row: Option<ExistingRow> = match requested_id {
        Some(id) => {
            sqlx::query_as(concat!(row_sql!(), " WHERE pc.id = $1"))
                .bind(id)
                .fetch_optional(&s.db)
                .await?
        }
        // No id: the row this company already holds, by its slug or by its exact name (the latter
        // covers a row created with `POST /api/portfolio`'s own slug derivation).
        None => {
            sqlx::query_as(concat!(
                row_sql!(),
                " WHERE pc.slug = $1 OR lower(btrim(pc.name)) = lower(btrim($2)) \
             ORDER BY (pc.slug = $1) DESC, pc.created_at ASC LIMIT 1"
            ))
            .bind(&derived_slug)
            .bind(&name)
            .fetch_optional(&s.db)
            .await?
        }
    };

    // ── The account already exists: REFRESH, never re-provision ─────────────────────────────────
    // Only the descriptive columns move. NOT `tenant_id` (the listing scope) and NOT `slug` (bound at
    // mint; re-deriving it would manufacture drift). The resolved account is written into
    // `settings.account_tenant_id` so the next push — and the panel — read the truth instead of
    // re-deriving it from a slug.
    if let Some(row) = existing_row.as_ref() {
        if let Some(account_id) = row.account_tenant_id {
            sqlx::query(
                r#"UPDATE portfolio_companies
                      SET name = $2, email = $3, description = $4,
                          settings = jsonb_set(COALESCE(settings, '{}'::jsonb),
                                               '{account_tenant_id}', to_jsonb($5::text), true),
                          updated_at = NOW()
                    WHERE id = $1"#,
            )
            .bind(row.id)
            .bind(&name)
            .bind(&email)
            .bind(&description)
            .bind(account_id.to_string())
            .execute(&s.db)
            .await?;

            return Ok(Json(json!({
                "status": "already_exists",
                "id": row.id.to_string(),
                "name": name,
                "email": email,
                "account_id": account_id.to_string(),
                "tenant_id": account_id.to_string(),
                "credentials_emailed": false,
                "note": "This company already has an account. Its contact details were refreshed and no new login was created, so no credentials email was sent."
            })));
        }
    }

    // From here this is a MINT — a new company, or an existing record that never had an account.
    // ONE EMAIL = ONE ACCOUNT (David 2026-12-06, kanban t_3fc9a11a): the comparison is
    // case-insensitive because the identity is (`idx_users_email_lower`, migration 264). A scoped
    // `email = $1` test let `MReed@…` through and the INSERT then 500'd on the index; the sentence
    // below is the same one every other door answers with, so the operator knows how to get in.
    let already_a_user: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE lower(email) = lower($1)")
            .bind(&email)
            .fetch_one(&s.db)
            .await
            .unwrap_or(0);
    if already_a_user > 0 {
        return Err(AppError::Duplicate(format!(
            "{} A person can belong to one workspace at a time, so use a different contact address \
             for this company's owner.",
            crate::auth::signup::account_exists_refusal()
        )));
    }

    let sync_id = existing_row
        .as_ref()
        .map(|r| r.id)
        .or(requested_id)
        .unwrap_or_else(Uuid::new_v4);
    // Converting a record: derive the workspace slug from the row's OWN slug so `tenants.slug` keeps
    // naming the company (the invariant the account test relies on).
    let base_slug = existing_row
        .as_ref()
        .map(|r| r.slug.clone())
        .unwrap_or(derived_slug);

    let generated_password = Uuid::new_v4()
        .to_string()
        .replace("-", "")
        .chars()
        .take(12)
        .collect::<String>();
    use argon2::password_hash::rand_core::OsRng;
    use argon2::password_hash::SaltString;
    use argon2::{Argon2, PasswordHasher};
    let salt = SaltString::generate(&mut OsRng);
    let argon2 = Argon2::default();
    let password_hash = argon2
        .hash_password(generated_password.as_bytes(), &salt)
        .map_err(|e| AppError::Hash(e.to_string()))?
        .to_string();

    // ── One unit: workspace + its plan + its owner + the portfolio row ──────────────────────────
    // All four commit together or not at all. Split, a failure past the tenant commit left an
    // account with no row (a retry then minted a second one) or a row pointing at a workspace with
    // no user (a retry took the `already_exists` arm and never created the owner).
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let now = chrono::Utc::now().naive_utc();
    let mut tx = s.db.begin().await?;

    // Slug: derive from the company, then take the first FREE one. `tenants.slug` carries UNIQUE
    // `tenants_slug_key`; `ON CONFLICT (slug) DO NOTHING` + a bounded retry turns a name collision
    // into a real account instead of a 500 straight from the index.
    let mut tenant_slug: Option<String> = None;
    for attempt in 0..6 {
        let candidate = if attempt == 0 {
            base_slug.clone()
        } else {
            format!("{}-{}", base_slug, attempt)
        };
        let inserted = sqlx::query(
            "INSERT INTO tenants (id, name, slug, is_portfolio) VALUES ($1, $2, $3, true) \
             ON CONFLICT (slug) DO NOTHING",
        )
        .bind(tenant_id)
        .bind(&name)
        .bind(&candidate)
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() == 1 {
            tenant_slug = Some(candidate);
            break;
        }
    }
    let tenant_slug = tenant_slug.ok_or_else(|| {
        AppError::Internal(format!(
            "portfolio_sync: no free tenants.slug for company '{}'",
            name
        ))
    })?;

    // The mint and its plan row commit TOGETHER (kanban t_6f225dd4): a tenant with no `tenant_plans`
    // row resolves through `module_registry::resolve`'s `no_plan` arm — every module granted and NO
    // numeric ceiling. Omitted `plan_slug` seats the platform default a signup gets; a chosen tier is
    // seated through the same one writer.
    match chosen_plan.as_ref() {
        Some(plan) => crate::billing::seat_plan(&mut tx, tenant_id, plan.id).await?,
        // No tier named: an owner/portfolio row gets the top plan (seat_top arm); a platform with
        // no active plan degrades to the self-serve default instead of failing the mint.
        None => match top_plan.as_ref() {
            Some((plan_id, _)) => crate::billing::seat_plan(&mut tx, tenant_id, *plan_id).await?,
            None => crate::billing::seat_default_plan(&mut tx, tenant_id).await?,
        },
    }

    // `role='owner'`: the role `auth::signup` writes for the first user of a workspace, and the one
    // the tenant shell's own gates accept.
    sqlx::query(
        "INSERT INTO users (id, email, password_hash, name, role, tenant_id, is_active, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, 'owner', $5, true, $6, $7)",
    )
    .bind(user_id)
    .bind(&email)
    .bind(&password_hash)
    .bind(&name)
    .bind(tenant_id)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        // The pre-check above cannot be atomic with this INSERT, so a racing push that mints the same
        // address twice loses HERE — and must still read as the one-email-one-account sentence, not a
        // 500 "Database error" (kanban t_3fc9a11a).
        if let sqlx::Error::Database(ref dbe) = e {
            if matches!(
                dbe.constraint(),
                Some("users_email_key")
                    | Some("idx_users_tenant_email")
                    | Some("idx_users_email_lower")
            ) {
                return AppError::Duplicate(crate::auth::signup::account_exists_refusal());
            }
        }
        AppError::Database(e)
    })?;

    // The row: a NEW company lands under the operator's tenant (the portfolio listing); a CONVERTED
    // record keeps its own `tenant_id` and `slug` — the conflict arm deliberately does not touch them
    // — and gains the account link.
    sqlx::query(
        r#"-- One statement, two arms: create the listing, or link the record that already exists.
           INSERT INTO portfolio_companies
               (id, tenant_id, name, slug, email, description, settings, created_at, updated_at)
           VALUES ($1, $2, $3, $4, $5, $6,
                   jsonb_build_object(
                       'account_tenant_id', $7::text,
                       'account_email', $5::text,
                       'account_plan', $8::text,
                       'account_login_created_at', to_jsonb(NOW()::text)
                   ),
                   NOW(), NOW())
           ON CONFLICT (id) DO UPDATE SET
               name = EXCLUDED.name,
               email = EXCLUDED.email,
               description = EXCLUDED.description,
               settings = COALESCE(portfolio_companies.settings, '{}'::jsonb) || EXCLUDED.settings,
               updated_at = NOW()"#,
    )
    .bind(sync_id)
    .bind(portfolio_tenant_id)
    .bind(&name)
    .bind(&tenant_slug)
    .bind(&email)
    .bind(&description)
    .bind(tenant_id.to_string())
    .bind(&seated_plan_slug)
    .execute(&mut *tx)
    .await?;

    // The new account's own key, in the SAME transaction (plan §6 rule 5, kanban t_a68c7658): this
    // door mints a portfolio company a real login, so its workspace must never be keyless. The
    // owner created one line above, so the key is attributed to them.
    crate::personal_api_keys::mint_account_key(&mut tx, tenant_id, Some(user_id), &name).await?;

    tx.commit().await?;

    // ── The credentials mail — the ONLY way the owner learns the password ───────────────────────
    // Post-commit and AWAITED, exactly as `auth::handlers::register` and `auth::team::mint_member`
    // do: the account is already real, so a slow or failing provider can never undo it — the worst
    // case is this response saying the mail did not go out, which is true. A failed send latches
    // `users.password_undelivered`, the state `POST /api/auth/initial-password` exists for.
    let credentials_emailed = crate::auth::signup::send_credentials_email(
        &s.db,
        tenant_id,
        &name,
        &email,
        &name,
        &generated_password,
    )
    .await;
    if !credentials_emailed {
        if let Err(e) = sqlx::query("UPDATE users SET password_undelivered = true WHERE id = $1")
            .bind(user_id)
            .execute(&s.db)
            .await
        {
            tracing::warn!(
                error = %e,
                user = %user_id,
                "portfolio_sync: could not mark the undelivered credential"
            );
        }
    }

    Ok(Json(json!({
        "status": "synced",
        "id": sync_id.to_string(),
        "name": name,
        "email": email,
        "tenant_id": tenant_id.to_string(),
        "user_id": user_id.to_string(),
        "user_created": true,
        "plan": seated_plan_slug,
        "credentials_emailed": credentials_emailed,
        "note": if credentials_emailed {
            "Account created and the login details were emailed to the owner."
        } else {
            "The account was created but the login email could not be sent, so the owner still has no password. Use \"Forgot password\" for that address, or send the details again once mail is working."
        }
    })))
}

/// "Acme, Inc." -> "acme-inc": lowercase, every non-alphanumeric ASCII byte becomes `-`, trimmed,
/// then clipped to 48 chars — the derivation `POST /api/portfolio` and this door already used for a
/// company's slug, extracted so both the row lookup and the `tenants.slug` mint agree.
fn company_slug(name: &str) -> String {
    let s: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let s = s.trim_matches('-').to_string();
    let s = s.replace("--", "-");
    let s = s.trim_matches('-').to_string();
    if s.is_empty() {
        "company".to_string()
    } else {
        s.chars().take(48).collect()
    }
}

/// POST /api/admin/tenants/bulk-delete — retire several workspaces in one call (kanban t_ac2fe688).
///
/// The counterpart of the same control in the IncentiveSwift and FunnelSwift panels, so an operator
/// no longer has to open a psql session to clear probe/junk workspaces out of the console's own
/// tenant list. Answers PER ID, so one refused or missing id cannot sink the batch — the panel shows
/// the reason next to the row that was kept.
///
/// Two deletes are refused by rule and cannot be forced from the panel:
///   * the workspace the caller is SIGNED IN AS — that is a lockout, not a cleanup;
///   * a portfolio company — `tenants.is_portfolio`, a name/slug carrying an owner marker, or ANY
///     company named in `portfolio_companies` (the registry the hub's own portfolio sync writes).
///     The registry is the authority (measured live 2026-11-15: it held five companies, the old
///     three-name constant here named three and `is_portfolio` was true for one, so BV Premiere
///     Products and Xride Drivers were one click from being destroyed). This panel now shares
///     `tenant_purge`'s guard instead of keeping its own list, so the two doors can never drift.
///
/// Everything else behaves as a plain `DELETE FROM tenants`: measured on the live DB (2026-10-10),
/// all 70 foreign keys that reference `tenants` are `ON DELETE CASCADE`, so no hand-rolled child
/// sweep is needed and a delete cannot strand orphan rows.
pub async fn bulk_delete_tenants(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub).await?;

    let raw_ids = req
        .get("ids")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let caller_tenant = c.aid.trim().to_string();
    let mut deleted: Vec<String> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();

    for v in raw_ids {
        let raw = v.as_str().unwrap_or_default().trim().to_string();
        let tid = match Uuid::parse_str(&raw) {
            Ok(t) => t,
            Err(_) => {
                failed.push(json!({"id": raw, "error": "not a valid id"}));
                continue;
            }
        };

        if tid.to_string() == caller_tenant {
            failed.push(json!({
                "id": raw,
                "error": "refusing to delete the workspace you are signed in as"
            }));
            continue;
        }

        // Decode honestly: `tenants.is_portfolio` is NULLABLE, so only a real `true` protects a row
        // — a NULL is unknown and is not promotion-worthy (the convention `list_all_tenants` uses).
        let row: Option<(String, String, Option<bool>)> = sqlx::query_as(
            "SELECT COALESCE(name, ''), COALESCE(slug, ''), is_portfolio FROM tenants WHERE id = $1",
        )
        .bind(tid)
        .fetch_optional(&s.db)
        .await?;

        let (name, slug, is_portfolio) = match row {
            Some(r) => r,
            None => {
                failed.push(json!({"id": raw, "error": "workspace not found"}));
                continue;
            }
        };

        if is_portfolio == Some(true) {
            failed.push(json!({
                "id": raw,
                "error": "refusing to delete a portfolio company (is_portfolio)"
            }));
            continue;
        }

        if let Some(hit) = crate::tenant_purge::protected_marker(&name, &slug) {
            failed.push(json!({
                "id": raw,
                "error": format!("refusing to delete a portfolio company ({})", hit)
            }));
            continue;
        }
        // …and the registry the hub's own sync writes is the authority, not this panel's old
        // three-name constant. One helper, shared with `tenant_purge`, so the two doors agree.
        match crate::tenant_purge::portfolio_registry_hit(&s.db, tid, &name, &slug).await {
            Ok(Some(company)) => {
                failed.push(json!({
                    "id": raw,
                    "error": format!("refusing to delete the portfolio company '{company}' (registry)")
                }));
                continue;
            }
            Ok(None) => {}
            Err(e) => {
                // A delete must never proceed on an UNKNOWN answer from the authority.
                failed.push(json!({"id": raw, "error": e.to_string()}));
                continue;
            }
        }

        match sqlx::query("DELETE FROM tenants WHERE id = $1")
            .bind(tid)
            .execute(&s.db)
            .await
        {
            Ok(r) if r.rows_affected() == 0 => {
                failed.push(json!({"id": raw, "error": "workspace not found"}))
            }
            Ok(_) => deleted.push(raw),
            Err(e) => failed.push(json!({"id": raw, "error": e.to_string()})),
        }
    }

    let status = if failed.is_empty() {
        "deleted"
    } else if deleted.is_empty() {
        "failed"
    } else {
        "partial"
    };

    Ok(Json(json!({
        "status": status,
        "deleted": deleted.len(),
        "deleted_ids": deleted,
        "failed": failed,
    })))
}
