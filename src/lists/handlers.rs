use super::models::*;
use crate::audit;
use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, Path, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde_json::json;
use uuid::Uuid;

/// GET /api/lists/subscribers — the newsletter per-list mapping read (kanban t_b6748c6a): each
/// city publication beside the existing "<City> - Subscribers" list it feeds, that list's live
/// member count, and the public subscribe address printed for the newsletter lane.
pub async fn newsletter_subscribers(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let rows: Vec<(
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        Option<i32>,
    )> = sqlx::query_as(
        "SELECT n.token, n.city, n.city_slug, n.publication, n.domain, n.tag_name,
                l.name, l.member_count
           FROM newsletter_public_lists n
           JOIN lists l ON l.id = n.list_id AND l.tenant_id = n.tenant_id
          WHERE n.tenant_id = $1 AND n.disabled_at IS NULL AND l.is_active = true
          ORDER BY n.city",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;
    let subscriptions: Vec<serde_json::Value> = rows
        .into_iter()
        .map(
            |(token, city, city_slug, publication, domain, tag_name, list_name, member_count)| {
                let base = crate::newsletter_public::PUBLIC_BASE_URL;
                json!({
                    "token": token,
                    "city": city,
                    "city_slug": city_slug,
                    "publication": publication,
                    "domain": domain,
                    "tag_name": tag_name,
                    "list_name": list_name,
                    "subscribers": member_count.unwrap_or(0),
                    "subscribe_url": format!("{base}/s/subscribe/{token}"),
                    "api_subscribe_url": format!("{base}/api/public/newsletter/{token}/subscribe"),
                    "api_unsubscribe_url": format!("{base}/api/public/newsletter/{token}/unsubscribe"),
                })
            },
        )
        .collect();
    Ok(Json(json!({ "subscriptions": subscriptions })))
}

pub async fn list(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    Ok(Json(
        json!({"lists": sqlx::query_as::<_,List>("SELECT * FROM lists WHERE tenant_id=$1 AND is_active=true ORDER BY name").bind(t).fetch_all(&s.db).await?}),
    ))
}
/// Refuse a rule the engine cannot run.
///
/// Measured live (2026-11-25): a rule built on `city` saved 200 and then evaluated to zero members, so an
/// unsupported condition looked exactly like a list nobody qualifies for. The console's dropdowns offer
/// only these fields, but an API caller or an agent can send anything, and a saved rule that silently does
/// nothing is worse than an error because it is believed.
fn check_rules(rules: &[crate::lists::models::ListRule]) -> Result<(), AppError> {
    const FIELDS: [&str; 11] = [
        "tag",
        "score",
        "contact_field",
        "deal_source",
        "deal_stage",
        "deal_date",
        // Behaviour: what the contact DID, from evidence the product already records.
        "email_opened",
        "link_clicked",
        "email_replied",
        "booking_attended",
        "last_activity",
    ];
    // Which operators each field can actually run. A pair the engine does not implement would answer with an
    // empty set — indistinguishable from "nobody qualifies" — so it is refused here instead.
    fn ops_for(field: &str) -> &'static [&'static str] {
        match field {
            "score" => &["gte", "lte", "equals"],
            "contact_field" => &["equals", "contains"],
            "deal_stage" => &["equals", "in"],
            // The behaviour arms all take a window; only "last activity" reads in both directions.
            "email_opened" | "link_clicked" | "email_replied" | "booking_attended" => {
                &["within_days"]
            }
            "last_activity" => &["within_days", "not_within_days"],
            _ => &["equals"],
        }
    }
    for r in rules {
        if !FIELDS.contains(&r.field.as_str()) {
            return Err(AppError::Validation(format!(
                "a rule cannot be built on \"{}\"; this list can evaluate: {}",
                r.field,
                FIELDS.join(", ")
            )));
        }
        let allowed = ops_for(&r.field);
        if !allowed.contains(&r.operator.as_str()) {
            return Err(AppError::Validation(format!(
                "\"{}\" cannot be used on \"{}\"; that field takes: {}",
                r.operator,
                r.field,
                allowed.join(", ")
            )));
        }
        if r.field == "contact_field" {
            let column = r.value.get("column").and_then(|v| v.as_str()).unwrap_or("");
            const COLUMNS: [&str; 9] = [
                "city",
                "state",
                "country",
                "job_title",
                "title",
                "company",
                "source",
                "score_category",
                "gender",
            ];
            if !COLUMNS.contains(&column) {
                return Err(AppError::Validation(format!(
                    "\"{column}\" is not a contact field a list can be built on; use one of: {}",
                    COLUMNS.join(", ")
                )));
            }
            if r.value
                .get("equals")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .is_empty()
            {
                return Err(AppError::Validation(format!(
                    "the rule on \"{column}\" has no value, so it can never match"
                )));
            }
        }
        // A BEHAVIOUR RULE'S VALUE IS A WINDOW IN DAYS (kanban t_d88caea0). "opened within 0 days"
        // and "opened within -5 days" are rules nobody can mean, and both evaluate to an empty list —
        // which is exactly what a malformed rule looks like from the console. Refuse them by name.
        if matches!(
            r.field.as_str(),
            "email_opened"
                | "link_clicked"
                | "email_replied"
                | "booking_attended"
                | "last_activity"
        ) {
            let days = r
                .value
                .get("days")
                .and_then(|v| v.as_i64())
                .or_else(|| r.value.as_i64());
            if !matches!(days, Some(d) if (1..=3650).contains(&d)) {
                return Err(AppError::Validation(format!(
                    "\"{}\" needs a number of days between 1 and 3650 (30 means \"within the last 30 days\")",
                    r.field
                )));
            }
        }
        let empty = match &r.value {
            serde_json::Value::Null => true,
            serde_json::Value::String(v) => v.trim().is_empty(),
            serde_json::Value::Array(v) => v.is_empty(),
            _ => false,
        };
        if empty {
            return Err(AppError::Validation(format!(
                "the rule on \"{}\" has no value, so it can never match",
                r.field
            )));
        }
    }
    Ok(())
}

pub async fn create(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(mut r): Json<CreateListRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    // FREE-TEXT HYGIENE BEFORE THE WRITE (`security::free_text`). Measured live 2026-11-26:
    // `POST /api/lists {"name":"L\u0000ist"}` answered 500 "Database error"; the description had
    // the same hole.
    r.name = crate::security::free_text::single_line(&r.name, "Name", 255)?;
    r.description = crate::security::free_text::nul_free(r.description);
    let lt = r.list_type.unwrap_or_else(|| "static".into());
    if lt != "static" && lt != "dynamic" {
        return Err(AppError::Validation(
            "list_type must be static/dynamic".into(),
        ));
    }
    if let Some(ref rules) = r.rules {
        check_rules(rules)?;
    }
    let rules = r
        .rules
        .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Array(vec![])));
    // THIS LIST'S OWN SENDER (kanban t_198daf74): validated here, so an unverified domain is a 4xx
    // naming the domain at save time rather than a broadcast that cannot leave later.
    let from_address = match r.from_address.as_deref() {
        Some(raw) => crate::sender_identity::clean_address(&s.db, t, raw).await?,
        None => None,
    };
    let from_name = match r.from_name.as_deref() {
        Some(raw) => {
            let cleaned = crate::sender_identity::clean_name(raw)?;
            if cleaned.is_empty() {
                None
            } else {
                Some(cleaned)
            }
        }
        None => None,
    };
    // THE LIST AND ITS WELCOME AUTOMATION ARE ONE WRITE (David, 2026-12-11). A list that exists
    // without a welcome automation is an incomplete list, so both rows commit together — a failure
    // minting the automation rolls the list back rather than leaving one half-built.
    let mut tx = s.db.begin().await?;
    let list = sqlx::query_as::<_,List>("INSERT INTO lists(id,tenant_id,name,description,list_type,dynamic_rules,from_address,from_name) VALUES($1,$2,$3,$4,$5,$6,$7,$8) RETURNING *")
        .bind(Uuid::new_v4()).bind(t).bind(&r.name).bind(&r.description).bind(&lt).bind(&rules).bind(&from_address).bind(&from_name).fetch_one(&mut *tx).await.map_err(|e| {
            if let sqlx::Error::Database(ref d) = e { if d.constraint() == Some("idx_lists_name_tenant") { return AppError::Duplicate(format!("List '{}' exists", r.name)); } }
            AppError::Database(e)
        })?;
    super::welcome::ensure_for_list(&mut *tx, t, list.id, &list.name).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(json!(list))))
}
pub async fn get(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    Ok(Json(json!(sqlx::query_as::<_, List>(
        "SELECT * FROM lists WHERE id=$1 AND tenant_id=$2"
    )
    .bind(id)
    .bind(t)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound(format!("List {id} not found")))?)))
}
pub async fn update(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(mut r): Json<UpdateListRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    // Same hygiene as the create door (see `security::free_text`): an edit carrying a NUL put a
    // 500 on the update with nothing written.
    if let Some(raw) = r.name.as_deref() {
        r.name = Some(crate::security::free_text::single_line(raw, "Name", 255)?);
    }
    r.description = crate::security::free_text::nul_free(r.description);
    if let Some(ref rules) = r.rules {
        check_rules(rules)?;
    }
    // THE TYPE IS NOW WRITTEN (2026-11-25). `UpdateListRequest` has carried `list_type` since the field was
    // added, but the UPDATE bound only name/description/rules/is_active — so switching a list from static to
    // dynamic, or freezing a dynamic one as static, answered 200 and changed nothing. Whatever the request
    // accepts, this statement saves.
    if let Some(ref lt) = r.list_type {
        if lt != "static" && lt != "dynamic" {
            return Err(AppError::Validation(
                "list_type must be static or dynamic".into(),
            ));
        }
    }
    if r.list_type.as_deref() == Some("dynamic") && r.rules.is_none() {
        // A dynamic list with no rules has no members; say so rather than letting it look broken.
        let existing: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT dynamic_rules FROM lists WHERE id = $1 AND tenant_id = $2")
                .bind(id)
                .bind(t)
                .fetch_optional(&s.db)
                .await?;
        let empty = existing
            .as_ref()
            .map(|v| v.is_null() || v == &serde_json::json!([]))
            .unwrap_or(true);
        if empty {
            return Err(AppError::Validation(
                "a dynamic list needs at least one rule, or nobody is ever on it".into(),
            ));
        }
    }
    let rules = r
        .rules
        .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Array(vec![])));
    // THE LIST'S OWN SENDER, tri-state (kanban t_198daf74): absent leaves it, '' clears it, a named
    // address must sit on a verified domain of THIS workspace (else a 4xx naming the domain).
    let from_address_given = r.from_address.is_some();
    let from_address_value: Option<String> = match r.from_address.as_deref() {
        Some(raw) => crate::sender_identity::clean_address(&s.db, t, raw).await?,
        None => None,
    };
    let from_name_given = r.from_name.is_some();
    let from_name_value: Option<String> = match r.from_name.as_deref() {
        Some(raw) => {
            let cleaned = crate::sender_identity::clean_name(raw)?;
            if cleaned.is_empty() {
                None
            } else {
                Some(cleaned)
            }
        }
        None => None,
    };
    Ok(Json(json!(sqlx::query_as::<_,List>("UPDATE lists SET name=COALESCE($1,name), description=COALESCE($2,description), list_type=COALESCE($7,list_type), dynamic_rules=COALESCE($3,dynamic_rules), is_active=COALESCE($4,is_active), from_address=CASE WHEN $8 THEN $9 ELSE from_address END, from_name=CASE WHEN $10 THEN $11 ELSE from_name END, updated_at=NOW() WHERE id=$5 AND tenant_id=$6 RETURNING *")
        .bind(&r.name).bind(&r.description).bind(&rules).bind(r.is_active).bind(id).bind(t).bind(&r.list_type).bind(from_address_given).bind(&from_address_value).bind(from_name_given).bind(&from_name_value).fetch_optional(&s.db).await.map_err(|e| {
            // 086 added idx_lists_name_tenant, so renaming a list onto an existing name in the
            // same tenant is now a real violation on this path too.
            if let sqlx::Error::Database(ref d) = e {
                if d.constraint() == Some("idx_lists_name_tenant") {
                    return AppError::Duplicate(format!("List '{}' exists", r.name.clone().unwrap_or_default()));
                }
            }
            AppError::Database(e)
        })?.ok_or(AppError::NotFound(format!("List {id} not found")))?)))
}
pub async fn delete(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let uid = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    // The name, read before the row goes (see contacts::delete).
    let gone: Option<String> =
        sqlx::query_scalar("SELECT name FROM lists WHERE id=$1 AND tenant_id=$2")
            .bind(id)
            .bind(t)
            .fetch_optional(&s.db)
            .await?;
    let r = sqlx::query("DELETE FROM lists WHERE id=$1 AND tenant_id=$2")
        .bind(id)
        .bind(t)
        .execute(&s.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("List {id} not found")));
    }
    if let Some(name) = gone {
        audit::logger::log_event(
            &s.db,
            t,
            Some(uid),
            "list.deleted",
            "list",
            Some(id),
            Some(json!({"name": name})),
            None,
        )
        .await;
    }
    Ok(Json(json!({"message":"Deleted"})))
}
pub async fn list_members(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    // WHO is on the list, not which uuid is on the list (kanban t_d88caea0). The member rows carried
    // only `contact_id`, so every list — and a behaviour list above all, where nobody chose the
    // members by hand — showed a column of hex. The name and address travel WITH the row now, joined
    // through the same tenant so a member can never print another workspace's contact.
    let rows = sqlx::query_as::<_, (Uuid, Uuid, bool, chrono::DateTime<chrono::Utc>, String, Option<String>, Option<String>, bool, Option<chrono::DateTime<chrono::Utc>>, Option<chrono::DateTime<chrono::Utc>>, Option<String>)>(
        "SELECT m.id, m.contact_id, m.added_manually, m.added_at, \
                trim(both ' ' from coalesce(c.first_name,'') || ' ' || coalesce(c.last_name,'')) AS name, \
                c.email, c.phone, c.sms_opt_in, c.sms_opt_in_at, sched.execute_at, sched.deferred_until \
           FROM list_members m \
           JOIN contacts c ON c.id = m.contact_id AND c.tenant_id = m.tenant_id \
           LEFT JOIN LATERAL ( \
                SELECT da.execute_at, da.condition_config->>'deferred_until' AS deferred_until \
                  FROM delayed_actions da \
                  JOIN automation_rules ar ON ar.id = da.source_rule_id \
                 WHERE ar.list_id = m.list_id AND ar.action_type = 'send_sms' \
                   AND da.entity_id = m.contact_id AND da.executed = false AND da.cancelled = false \
                 ORDER BY da.created_at DESC LIMIT 1 \
           ) sched ON true \
          WHERE m.list_id = $1 AND m.tenant_id = $2 \
          ORDER BY m.added_at DESC",
    )
    .bind(id)
    .bind(t)
    .fetch_all(&s.db)
    .await?;
    let members: Vec<serde_json::Value> = rows
        .into_iter()
        .map(
            |(
                mid,
                cid,
                manual,
                added_at,
                name,
                email,
                phone,
                sms_opt_in,
                sms_opt_in_at,
                sms_due,
                deferred_until,
            )| {
                json!({
                    "id": mid,
                    "list_id": id,
                    "contact_id": cid,
                    "name": if name.is_empty() { None } else { Some(name) },
                    "email": email,
                    "phone": phone,
                    // The list screen shows WHY a welcome text did or did not go out: a number alone is
                    // not consent, so the row says which it is rather than leaving a silent gap.
                    "sms_opt_in": sms_opt_in,
                    "sms_opt_in_at": sms_opt_in_at,
                    "sms_state": if sms_opt_in {
                        "consent"
                    } else if phone.is_some() {
                        "no_consent"
                    } else {
                        "no_number"
                    },
                    // A text that arrived outside the contact's 09:00-20:00 window is WAITING: say
                    // when it goes, so a quiet-hours deferral never looks like a lost text.
                    "sms_scheduled_for": deferred_until.clone().or(sms_due.map(|d| d.to_rfc3339())),
                    "sms_deferred_for_quiet_hours": deferred_until.is_some(),
                    "added_manually": manual,
                    "added_at": added_at,
                })
            },
        )
        .collect();
    Ok(Json(json!({ "members": members })))
}
pub async fn add_member(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<AddMemberRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let m = sqlx::query_as::<_,ListMember>("INSERT INTO list_members(id,list_id,contact_id,tenant_id,added_manually) VALUES($1,$2,$3,$4,true) RETURNING *")
        .bind(Uuid::new_v4()).bind(id).bind(r.contact_id).bind(t).fetch_one(&s.db).await.map_err(|e| {
            if let sqlx::Error::Database(ref d) = e { if d.constraint() == Some("list_members_list_id_contact_id_key") { return AppError::Duplicate("Already a member".into()); } }
            AppError::Database(e)
        })?;
    crate::automation::engine::fire_list_trigger(&s.db, t, r.contact_id, id, "ListAdded").await;
    Ok((StatusCode::CREATED, Json(json!(m))))
}
pub async fn remove_member(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path((lid, cid)): Path<(Uuid, Uuid)>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let r =
        sqlx::query("DELETE FROM list_members WHERE list_id=$1 AND contact_id=$2 AND tenant_id=$3")
            .bind(lid)
            .bind(cid)
            .bind(t)
            .execute(&s.db)
            .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound("Member not found".into()));
    }
    crate::automation::engine::fire_list_trigger(&s.db, t, cid, lid, "ListRemoved").await;
    Ok(Json(json!({"message":"Removed"})))
}
pub async fn evaluate_list(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let list = sqlx::query_as::<_, List>("SELECT * FROM lists WHERE id=$1 AND tenant_id=$2")
        .bind(id)
        .bind(t)
        .fetch_optional(&s.db)
        .await?
        .ok_or(AppError::NotFound(format!("List {id} not found")))?;
    if list.list_type != "dynamic" {
        return Err(AppError::BadRequest(
            "Only dynamic lists can be evaluated".into(),
        ));
    }
    Ok(Json(json!(
        crate::lists::evaluator::evaluate_dynamic_list(&s.db, &list).await?
    )))
}

/// GET /api/lists/:id/welcome — what this list's welcome automation IS, both channels.
pub async fn get_welcome(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    ensure_list_owned(&s, t, id).await?;
    Ok(Json(
        super::welcome::state(&s.db, t, id)
            .await
            .map_err(AppError::Database)?,
    ))
}

/// PUT /api/lists/:id/welcome — edit ONE list's email or SMS channel.
///
/// Body: `{"email": {"on": true, "delay_seconds": 60, "template_id": "...", "subject": "...",
/// "body": "..."}, "sms": {...}}`. Every field optional; only the channels present are written.
pub async fn put_welcome(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    ensure_list_owned(&s, t, id).await?;
    for (key, action_type) in [
        ("email", super::welcome::CHANNEL_EMAIL),
        ("sms", super::welcome::CHANNEL_SMS),
    ] {
        let Some(channel) = body.get(key) else {
            continue;
        };
        let written = super::welcome::update_channel(&s.db, t, id, action_type, channel)
            .await
            .map_err(|e| match e {
                sqlx::Error::RowNotFound => AppError::Validation(format!(
                    "the {key} template named does not belong to this workspace"
                )),
                other => AppError::Database(other),
            })?;
        if written.is_none() {
            return Err(AppError::NotFound(format!(
                "this list has no welcome {key} channel"
            )));
        }
    }
    Ok(Json(super::welcome::state(&s.db, t, id).await?))
}

async fn ensure_list_owned(s: &AppState, tenant_id: Uuid, list_id: Uuid) -> ApiResult<()> {
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM lists WHERE id = $1 AND tenant_id = $2)")
            .bind(list_id)
            .bind(tenant_id)
            .fetch_one(&s.db)
            .await?;
    if !exists {
        return Err(AppError::NotFound(format!("List {list_id} not found")));
    }
    Ok(())
}
