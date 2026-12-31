//! CARD 22 — THE CANVAS HOST: CoreSwift's side of the `flow-canvas` automation crate.
//!
//! The crate owns the flow graph, the validator, the executor, the templates and the API. It reaches
//! CoreSwift through ONE trait, `CrmHost` (plus optional bridges). This file is that trait, pointed
//! at CoreSwift's own tables: `contacts`, `tag_assignments` + `tags`, `contact_field_values` +
//! `custom_fields`, `opportunities` + `pipeline_stages`, `tasks`, `notifications`,
//! `round_robin_teams` / `round_robin_members`, `booking_calendars`.
//!
//! Nothing here invents a second copy of a CoreSwift rule: the message cap asks
//! `message_cap::service::caps_for` / `usage_for` / `over_cap` (the same numbers the Dec 28 cap
//! enforces), and every query is scoped by the tenant the trait passes in — which comes from the
//! signed-in session, never from a request body.

use async_trait::async_trait;
use chrono::{NaiveDate, Utc};
use flow_canvas::host::*;
use serde_json::{json, Map, Value};
use sqlx::PgPool;
use uuid::Uuid;

pub struct CoreSwiftHost {
    pub db: PgPool,
}

/// A tenant id arrives as a string from the session; CoreSwift's ids are UUIDs.
fn tid(s: &str) -> Result<Uuid, HostError> {
    Uuid::parse_str(s).map_err(|_| HostError::fatal(format!("'{s}' is not an account id")))
}
fn cid(s: &str) -> Result<Uuid, HostError> {
    Uuid::parse_str(s).map_err(|_| HostError::fatal(format!("'{s}' is not a contact id")))
}

impl CoreSwiftHost {
    pub fn new(db: PgPool) -> Self {
        Self { db }
    }

    /// The contact's tag names (lower-cased for comparison, as the app compares them).
    async fn tags_of(&self, tenant: Uuid, contact: Uuid) -> Vec<String> {
        sqlx::query_scalar::<_, String>(
            "SELECT t.name FROM tag_assignments ta JOIN tags t ON t.id = ta.tag_id \
              WHERE ta.tenant_id = $1 AND ta.entity_type = 'contact' AND ta.entity_id = $2 \
              ORDER BY t.name",
        )
        .bind(tenant)
        .bind(contact)
        .fetch_all(&self.db)
        .await
        .unwrap_or_default()
    }

    /// Find-or-create a tag by name, the way the app's tag service does.
    async fn tag_id(&self, tenant: Uuid, name: &str) -> Result<Uuid, HostError> {
        if let Some(id) = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM tags WHERE tenant_id = $1 AND lower(name) = lower($2) LIMIT 1",
        )
        .bind(tenant)
        .bind(name)
        .fetch_optional(&self.db)
        .await
        .map_err(|e| HostError::fatal(format!("tag lookup: {e}")))?
        {
            return Ok(id);
        }
        let id = Uuid::new_v4();
        sqlx::query("INSERT INTO tags (id, tenant_id, name, is_active) VALUES ($1, $2, $3, true)")
            .bind(id)
            .bind(tenant)
            .bind(name)
            .execute(&self.db)
            .await
            .map_err(|e| HostError::fatal(format!("tag create: {e}")))?;
        Ok(id)
    }
}

#[async_trait]
impl CrmHost for CoreSwiftHost {
    async fn contact(&self, tenant: &str, contact_id: &str) -> HostResult<Option<Contact>> {
        let (tenant_id, id) = (tid(tenant)?, cid(contact_id)?);
        type Row = (
            Uuid,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<i32>,
            Option<String>,
            Option<String>,
            Option<Value>,
        );
        let row: Option<Row> = sqlx::query_as(
            "SELECT id, first_name, last_name, email, phone, score, score_category, city, metadata \
               FROM contacts WHERE id = $1 AND tenant_id = $2",
        )
        .bind(id)
        .bind(tenant_id)
        .fetch_optional(&self.db)
        .await
        .map_err(|e| HostError::fatal(format!("contact read: {e}")))?;
        let Some((id, first, last, email, phone, score, band, city, metadata)) = row else {
            return Ok(None);
        };
        let tags = self.tags_of(tenant_id, id).await;
        let mut fields: Map<String, Value> = Map::new();
        if let Some(city) = city {
            fields.insert("city".into(), json!(city));
        }
        if let Some(Value::Object(m)) = metadata {
            for (k, v) in m {
                fields.insert(k, v);
            }
        }
        // Custom field answers by key (so `{{contact.<key>}}` works in a message).
        if let Ok(rows) = sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT cf.key, cfv.value FROM contact_field_values cfv \
               JOIN custom_fields cf ON cf.id = cfv.field_id \
              WHERE cfv.tenant_id = $1 AND cfv.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(id)
        .fetch_all(&self.db)
        .await
        {
            for (k, v) in rows {
                if let Some(v) = v {
                    fields.insert(k, json!(v));
                }
            }
        }
        // Opted out: a suppression row for this address in this workspace.
        let opted_out: bool = match email.clone() {
            Some(address) => sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM email_suppressions \
                                WHERE tenant_id = $1 AND lower(email) = lower($2))",
            )
            .bind(tenant_id)
            .bind(address)
            .fetch_one(&self.db)
            .await
            .unwrap_or(false),
            None => false,
        };
        Ok(Some(Contact {
            id: id.to_string(),
            first_name: first,
            last_name: last,
            email,
            phone,
            tags,
            fields,
            score: score.map(|s| s as f64),
            score_band: band,
            owner_id: None,
            timezone: None,
            email_opted_out: opted_out,
        }))
    }

    async fn add_tag(&self, tenant: &str, contact_id: &str, tag: &str) -> HostResult<()> {
        // An unknown tag is created, never silently dropped: a canvas block names a tag the
        // account may not have made yet, and the dropdown only lists what exists today.
        let (tenant_id, contact) = (tid(tenant)?, cid(contact_id)?);
        if self.contact(tenant, contact_id).await?.is_none() {
            return Err(HostError::fatal("that contact is not in this account"));
        }
        let tag_id = self.tag_id(tenant_id, tag).await?;
        sqlx::query(
            "INSERT INTO tag_assignments (id, tag_id, entity_type, entity_id, tenant_id, assigned_at) \
             VALUES ($1, $2, 'contact', $3, $4, now())",
        )
        .bind(Uuid::new_v4())
        .bind(tag_id)
        .bind(contact)
        .bind(tenant_id)
        .execute(&self.db)
        .await
        .map_err(|e| HostError::fatal(format!("tag assign: {e}")))?;
        Ok(())
    }

    async fn remove_tag(&self, tenant: &str, contact_id: &str, tag: &str) -> HostResult<()> {
        let (tenant_id, contact) = (tid(tenant)?, cid(contact_id)?);
        sqlx::query(
            "DELETE FROM tag_assignments ta USING tags t \
              WHERE ta.tag_id = t.id AND ta.tenant_id = $1 AND ta.entity_type = 'contact' \
                AND ta.entity_id = $2 AND lower(t.name) = lower($3)",
        )
        .bind(tenant_id)
        .bind(contact)
        .bind(tag)
        .execute(&self.db)
        .await
        .map_err(|e| HostError::fatal(format!("tag remove: {e}")))?;
        Ok(())
    }

    async fn set_field(
        &self,
        tenant: &str,
        contact_id: &str,
        field: &str,
        value: &str,
    ) -> HostResult<()> {
        let (tenant_id, contact) = (tid(tenant)?, cid(contact_id)?);
        // A standard column is written as a column; anything else is a custom field by key,
        // created if the account has not used it yet. Each whitelisted column has its OWN static
        // statement (gate rule 5d: SQL is never built at run time).
        let standard_sql: Option<&'static str> = match field {
            "first_name" => Some("UPDATE contacts SET first_name = $1, updated_at = now() WHERE id = $2 AND tenant_id = $3"),
            "last_name" => Some("UPDATE contacts SET last_name = $1, updated_at = now() WHERE id = $2 AND tenant_id = $3"),
            "email" => Some("UPDATE contacts SET email = $1, updated_at = now() WHERE id = $2 AND tenant_id = $3"),
            "phone" => Some("UPDATE contacts SET phone = $1, updated_at = now() WHERE id = $2 AND tenant_id = $3"),
            "company" => Some("UPDATE contacts SET company = $1, updated_at = now() WHERE id = $2 AND tenant_id = $3"),
            "job_title" => Some("UPDATE contacts SET job_title = $1, updated_at = now() WHERE id = $2 AND tenant_id = $3"),
            "city" => Some("UPDATE contacts SET city = $1, updated_at = now() WHERE id = $2 AND tenant_id = $3"),
            "state" => Some("UPDATE contacts SET state = $1, updated_at = now() WHERE id = $2 AND tenant_id = $3"),
            "country" => Some("UPDATE contacts SET country = $1, updated_at = now() WHERE id = $2 AND tenant_id = $3"),
            "postal_code" => Some("UPDATE contacts SET postal_code = $1, updated_at = now() WHERE id = $2 AND tenant_id = $3"),
            "notes" => Some("UPDATE contacts SET notes = $1, updated_at = now() WHERE id = $2 AND tenant_id = $3"),
            _ => None,
        };
        if let Some(sql) = standard_sql {
            sqlx::query(sql)
                .bind(value)
                .bind(contact)
                .bind(tenant_id)
                .execute(&self.db)
                .await
                .map_err(|e| HostError::fatal(format!("contact field: {e}")))?;
            return Ok(());
        }
        let field_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM custom_fields WHERE tenant_id = $1 AND key = $2 AND archived_at IS NULL LIMIT 1",
        )
        .bind(tenant_id)
        .bind(field)
        .fetch_optional(&self.db)
        .await
        .map_err(|e| HostError::fatal(format!("field lookup: {e}")))?;
        let field_id = match field_id {
            Some(id) => id,
            None => {
                let id = Uuid::new_v4();
                sqlx::query(
                    "INSERT INTO custom_fields (id, tenant_id, key, label, kind, created_at, updated_at) \
                     VALUES ($1, $2, $3, $3, 'text', now(), now())",
                )
                .bind(id)
                .bind(tenant_id)
                .bind(field)
                .execute(&self.db)
                .await
                .map_err(|e| HostError::fatal(format!("field create: {e}")))?;
                id
            }
        };
        let existing: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM contact_field_values WHERE tenant_id = $1 AND contact_id = $2 AND field_id = $3 LIMIT 1",
        )
        .bind(tenant_id)
        .bind(contact)
        .bind(field_id)
        .fetch_optional(&self.db)
        .await
        .unwrap_or(None);
        match existing {
            Some(row) => {
                sqlx::query(
                    "UPDATE contact_field_values SET value = $1, updated_at = now() WHERE id = $2",
                )
                .bind(value)
                .bind(row)
                .execute(&self.db)
                .await
                .map_err(|e| HostError::fatal(format!("field write: {e}")))?;
            }
            None => {
                sqlx::query(
                    "INSERT INTO contact_field_values (id, contact_id, field_id, value, tenant_id, created_at, updated_at) \
                     VALUES ($1, $2, $3, $4, $5, now(), now())",
                )
                .bind(Uuid::new_v4())
                .bind(contact)
                .bind(field_id)
                .bind(value)
                .bind(tenant_id)
                .execute(&self.db)
                .await
                .map_err(|e| HostError::fatal(format!("field insert: {e}")))?;
            }
        }
        Ok(())
    }

    async fn move_deal_stage(
        &self,
        tenant: &str,
        contact_id: &str,
        pipeline_id: &str,
        stage_id: &str,
    ) -> HostResult<()> {
        let (tenant_id, contact) = (tid(tenant)?, cid(contact_id)?);
        let stage = Uuid::parse_str(stage_id)
            .map_err(|_| HostError::fatal(format!("'{stage_id}' is not a stage id")))?;
        let pipeline =
            if pipeline_id.trim().is_empty() {
                None
            } else {
                Some(Uuid::parse_str(pipeline_id).map_err(|_| {
                    HostError::fatal(format!("'{pipeline_id}' is not a pipeline id"))
                })?)
            };
        // The contact's open deal in that pipeline (or the most recently touched open one).
        let deal: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM opportunities \
              WHERE tenant_id = $1 AND contact_id = $2 AND NOT is_won AND NOT is_lost \
                AND ($3::uuid IS NULL OR pipeline_id = $3) \
              ORDER BY updated_at DESC NULLS LAST, created_at DESC LIMIT 1",
        )
        .bind(tenant_id)
        .bind(contact)
        .bind(pipeline)
        .fetch_optional(&self.db)
        .await
        .map_err(|e| HostError::fatal(format!("deal lookup: {e}")))?;
        let Some(deal) = deal else {
            return Err(HostError::fatal("this contact has no open deal to move"));
        };
        sqlx::query("UPDATE opportunities SET stage_id = $1, stage_entered_at = now(), updated_at = now() WHERE id = $2 AND tenant_id = $3")
            .bind(stage)
            .bind(deal)
            .bind(tenant_id)
            .execute(&self.db)
            .await
            .map_err(|e| HostError::fatal(format!("deal move: {e}")))?;
        Ok(())
    }

    async fn create_task(&self, tenant: &str, req: TaskRequest) -> HostResult<String> {
        let (tenant_id, contact) = (tid(tenant)?, cid(&req.contact_id)?);
        // The idempotency key makes a retry a no-op instead of a second task.
        let existing: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM tasks WHERE tenant_id = $1 AND source_key = $2 LIMIT 1",
        )
        .bind(tenant_id)
        .bind(&req.idempotency_key)
        .fetch_optional(&self.db)
        .await
        .unwrap_or(None);
        if let Some(id) = existing {
            return Ok(id.to_string());
        }
        let id = Uuid::new_v4();
        let assigned: Option<Uuid> = req
            .assign_to
            .as_deref()
            .and_then(|s| Uuid::parse_str(s).ok());
        // `source` names the feature bucket: tasks_source_check allows manual, score_threshold,
        // automation and template — "automation_canvas" was refused by the check constraint and
        // the task block failed (measured live 2026-12-31). The canvas IS an automation.
        sqlx::query(
            "INSERT INTO tasks (id, tenant_id, title, contact_id, status, priority, assigned_to, source, source_key, due_date, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, 'open', 'normal', $5, 'automation', $6, $7, now(), now())",
        )
        .bind(id)
        .bind(tenant_id)
        .bind(&req.title)
        .bind(contact)
        .bind(assigned)
        .bind(&req.idempotency_key)
        .bind(req.due_at.map(|d| d.date_naive()))
        .execute(&self.db)
        .await
        .map_err(|e| HostError::fatal(format!("task create: {e}")))?;
        Ok(id.to_string())
    }

    async fn assign_owner(
        &self,
        tenant: &str,
        contact_id: &str,
        user_id: Option<&str>,
        group_id: Option<&str>,
    ) -> HostResult<String> {
        let (tenant_id, contact) = (tid(tenant)?, cid(contact_id)?);
        // Round robin: rotate through the group's active members by who was assigned least
        // recently, which is the same shape the app's round-robin uses.
        let owner: Option<Uuid> = if let Some(uid) = user_id {
            Uuid::parse_str(uid).ok()
        } else if let Some(gid) = group_id {
            let group = Uuid::parse_str(gid)
                .map_err(|_| HostError::fatal(format!("'{gid}' is not a group id")))?;
            sqlx::query_scalar(
                "SELECT rm.user_id FROM round_robin_members rm \
                  WHERE rm.tenant_id = $1 AND rm.team_id = $2 AND rm.is_active \
                  ORDER BY (SELECT max(assigned_at) FROM round_robin_assignments ra \
                             WHERE ra.tenant_id = $1 AND ra.user_id = rm.user_id) NULLS FIRST \
                  LIMIT 1",
            )
            .bind(tenant_id)
            .bind(group)
            .fetch_optional(&self.db)
            .await
            .unwrap_or(None)
        } else {
            None
        };
        let Some(owner) = owner else {
            return Err(HostError::fatal("nobody is available to own this contact"));
        };
        // The owner of a contact in CoreSwift is the owner of its open deal when there is one;
        // written there so the pipeline board agrees with the automation.
        sqlx::query(
            "UPDATE opportunities SET owner_id = $1, updated_at = now() \
              WHERE tenant_id = $2 AND contact_id = $3 AND NOT is_won AND NOT is_lost",
        )
        .bind(owner)
        .bind(tenant_id)
        .bind(contact)
        .execute(&self.db)
        .await
        .map_err(|e| HostError::fatal(format!("owner assign: {e}")))?;
        if let Some(gid) = group_id.and_then(|g| Uuid::parse_str(g).ok()) {
            let _ = sqlx::query(
                "INSERT INTO round_robin_assignments (id, tenant_id, team_id, user_id, assigned_at) \
                 VALUES ($1, $2, $3, $4, now())",
            )
            .bind(Uuid::new_v4())
            .bind(tenant_id)
            .bind(gid)
            .bind(owner)
            .execute(&self.db)
            .await;
        }
        Ok(owner.to_string())
    }

    async fn notify(
        &self,
        tenant: &str,
        user_ids: &[String],
        contact_id: &str,
        message: &str,
    ) -> HostResult<()> {
        let tenant_id = tid(tenant)?;
        let contact = Uuid::parse_str(contact_id).ok();
        let targets: Vec<Uuid> = if user_ids.is_empty() {
            // Nobody named: the workspace's active owner gets it, so a team alert is never a
            // message into an empty room.
            sqlx::query_scalar("SELECT id FROM users WHERE tenant_id = $1 AND (is_active IS NULL OR is_active) ORDER BY (role = 'owner' OR role = 'account_owner') DESC, created_at LIMIT 3")
                .bind(tenant_id)
                .fetch_all(&self.db)
                .await
                .unwrap_or_default()
        } else {
            user_ids
                .iter()
                .filter_map(|u| Uuid::parse_str(u).ok())
                .collect()
        };
        for user in targets {
            let _ = sqlx::query(
                "INSERT INTO notifications (id, tenant_id, user_id, title, body, message, notification_type, is_read, read, metadata, created_at) \
                 VALUES ($1, $2, $3, $4, $5, $5, 'automation', false, false, $6, now())",
            )
            .bind(Uuid::new_v4())
            .bind(tenant_id)
            .bind(user)
            .bind("Automation alert")
            .bind(message)
            .bind(json!({ "contact_id": contact, "source": "automation_canvas" }))
            .execute(&self.db)
            .await;
        }
        Ok(())
    }

    async fn send_email(&self, tenant: &str, req: EmailRequest) -> HostResult<String> {
        let tenant_id = tid(tenant)?;
        let contact = cid(&req.contact_id)?;
        let email: Option<String> =
            sqlx::query_scalar("SELECT email FROM contacts WHERE id = $1 AND tenant_id = $2")
                .bind(contact)
                .bind(tenant_id)
                .fetch_optional(&self.db)
                .await
                .map_err(|e| HostError::fatal(format!("contact email: {e}")))?
                .flatten();
        let Some(email) = email.filter(|e| e.contains('@')) else {
            return Err(HostError::fatal("this contact has no email address"));
        };
        // The sender is CoreSwift's own mailer (the same one the booking page and the ad emails
        // use); the canvas never sends anything itself.
        crate::email::send_plain_email(&self.db, tenant_id, &email, &req.subject, &req.body)
            .await
            .map_err(|e| HostError::retryable(format!("mailer: {e}")))?;
        // Counted against the same cap everything else is counted against.
        let _ = crate::message_cap::service::admit(
            &self.db,
            &crate::message_cap::service::AdmitRequest {
                tenant_id,
                contact_id: contact,
                channel: "email".to_string(),
                source: "automation_canvas".to_string(),
                rule_id: None,
                campaign_id: None,
                priority: "normal".to_string(),
                detail: json!({ "subject": req.subject, "idempotency_key": req.idempotency_key }),
            },
        )
        .await;
        Ok(req.idempotency_key)
    }

    async fn message_cap(
        &self,
        tenant: &str,
        contact_id: &str,
        channel: Channel,
        _marketing: bool,
    ) -> HostResult<CapDecision> {
        let tenant_id = tid(tenant)?;
        let contact = cid(contact_id)?;
        let caps = crate::message_cap::service::caps_for(&self.db, tenant_id).await;
        let usage = crate::message_cap::service::usage_for(&self.db, tenant_id, contact)
            .await
            .map_err(|e| HostError::retryable(format!("cap usage: {e}")))?;
        let ch = match channel {
            Channel::Email => "email",
            Channel::Sms => "sms",
            Channel::Voice => "call",
        };
        match crate::message_cap::service::over_cap(&caps, ch, &usage) {
            None => Ok(CapDecision::Allow),
            Some(reason) => {
                if reason.contains("never") || reason.contains("no ") {
                    return Ok(CapDecision::Skip(reason));
                }
                // Over the daily or weekly cap: try again when the window moves.
                let defer = if reason.contains("24 hours") {
                    Utc::now() + chrono::Duration::hours(24)
                } else {
                    Utc::now() + chrono::Duration::days(7)
                };
                Ok(CapDecision::DeferUntil(defer))
            }
        }
    }

    async fn calendar_link(&self, tenant: &str, calendar_id: &str) -> HostResult<Option<String>> {
        let tenant_id = tid(tenant)?;
        let id = match Uuid::parse_str(calendar_id) {
            Ok(id) => id,
            Err(_) => return Ok(None),
        };
        let slug: Option<String> = sqlx::query_scalar(
            "SELECT slug FROM booking_calendars WHERE id = $1 AND tenant_id = $2",
        )
        .bind(id)
        .bind(tenant_id)
        .fetch_optional(&self.db)
        .await
        .unwrap_or(None);
        Ok(slug.map(|s| format!("https://book.coreswiftcrm.com/{}", s)))
    }

    /// An unreleased contact import holds its contacts: automatic canvas starts skip them.
    async fn contact_on_hold(&self, tenant: &str, contact_id: &str) -> bool {
        let (Ok(tenant_id), Ok(id)) = (tid(tenant), Uuid::parse_str(contact_id)) else {
            return false;
        };
        sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM import_jobs j WHERE j.tenant_id=$1) AND import_on_hold($2)")
            .bind(tenant_id)
            .bind(id)
            .fetch_one(&self.db)
            .await
            .unwrap_or(false)
    }

    async fn contacts_with_date(
        &self,
        tenant: &str,
        field: &str,
        date: NaiveDate,
        yearly: bool,
    ) -> HostResult<Vec<String>> {
        let tenant_id = tid(tenant)?;
        // Two places a date can live: a custom field value (by key) or the contact's metadata.
        let rows: Vec<Uuid> = sqlx::query_scalar(
            "SELECT cfv.contact_id FROM contact_field_values cfv \
               JOIN custom_fields cf ON cf.id = cfv.field_id \
              WHERE cfv.tenant_id = $1 AND cf.key = $2 AND cfv.value IS NOT NULL \
                AND ( (NOT $4 AND cfv.value::text = $3) \
                   OR ($4 AND to_char(NULLIF(regexp_replace(cfv.value::text, '[^0-9]', '', 'g'), '')::date, 'MM-DD') = $5) ) \
                AND NOT import_on_hold(cfv.contact_id)",
        )
        .bind(tenant_id)
        .bind(field)
        .bind(date.format("%Y-%m-%d").to_string())
        .bind(yearly)
        .bind(date.format("%m-%d").to_string())
        .fetch_all(&self.db)
        .await
        .unwrap_or_default();
        Ok(rows.into_iter().map(|id| id.to_string()).collect())
    }

    async fn lookup(
        &self,
        tenant: &str,
        kind: LookupKind,
        parent: Option<&str>,
    ) -> HostResult<Vec<LookupItem>> {
        let tenant_id = tid(tenant)?;
        let parent_id = parent.and_then(|p| Uuid::parse_str(p).ok());
        let rows: Vec<(Uuid, String)> = match kind {
            LookupKind::Tags => sqlx::query_as("SELECT id, name FROM tags WHERE tenant_id = $1 AND is_active ORDER BY name")
                .bind(tenant_id).fetch_all(&self.db).await,
            LookupKind::Calendars => sqlx::query_as("SELECT id, name FROM booking_calendars WHERE tenant_id = $1 ORDER BY name")
                .bind(tenant_id).fetch_all(&self.db).await,
            LookupKind::Pipelines => sqlx::query_as("SELECT id, name FROM pipelines WHERE tenant_id = $1 AND is_active ORDER BY name")
                .bind(tenant_id).fetch_all(&self.db).await,
            LookupKind::Stages => sqlx::query_as("SELECT id, name FROM pipeline_stages WHERE tenant_id = $1 AND ($2::uuid IS NULL OR pipeline_id = $2) ORDER BY position, name")
                .bind(tenant_id).bind(parent_id).fetch_all(&self.db).await,
            LookupKind::Users => sqlx::query_as("SELECT id, coalesce(nullif(full_name,''), email) FROM users WHERE tenant_id = $1 AND (is_active IS NULL OR is_active) ORDER BY 2")
                .bind(tenant_id).fetch_all(&self.db).await,
            LookupKind::Groups => sqlx::query_as("SELECT id, name FROM round_robin_teams WHERE tenant_id = $1 AND is_active ORDER BY name")
                .bind(tenant_id).fetch_all(&self.db).await,
            LookupKind::Links => sqlx::query_as("SELECT id, coalesce(label, slug, url) FROM tracked_links WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT 200")
                .bind(tenant_id).fetch_all(&self.db).await,
            // The lead forms a person actually fills in (the prequal form pages). A calendar's own
            // booking questions are not a form anyone "submits" for a form_submitted start block.
            LookupKind::Forms => sqlx::query_as("SELECT id, title FROM prequal_forms WHERE tenant_id = $1 AND is_active ORDER BY title")
                .bind(tenant_id).fetch_all(&self.db).await,
            LookupKind::Fields | LookupKind::DateFields => sqlx::query_as("SELECT id, key FROM custom_fields WHERE tenant_id = $1 AND archived_at IS NULL ORDER BY key")
                .bind(tenant_id).fetch_all(&self.db).await,
            LookupKind::EmailTemplates => sqlx::query_as("SELECT id, coalesce(name,'Template') FROM message_templates WHERE tenant_id = $1 ORDER BY name LIMIT 200")
                .bind(tenant_id).fetch_all(&self.db).await,
            // The three bridges: not connected yet, so the dropdown is empty rather than a lie.
            LookupKind::Agents | LookupKind::IncentiveCampaigns => Ok(Vec::new()),
        }
        .map_err(|e| HostError::fatal(format!("lookup: {e}")))?;
        Ok(rows
            .into_iter()
            .map(|(id, name)| LookupItem {
                id: id.to_string(),
                name,
                hint: None,
            })
            .collect())
    }

    async fn tenant_timezone(&self, _tenant: &str) -> HostResult<Option<String>> {
        // CoreSwift keeps no workspace time zone of its own yet; the booking calendars carry one.
        // UTC is what the executor falls back to, and a date block reads it as UTC unless set.
        Ok(None)
    }
}

// ── WIRING (Card 22 steps 4-5): one canvas for the process, the screen behind our auth, the worker ──

use std::sync::{Arc, OnceLock};

/// The engine, kept so any CoreSwift code can fire a canvas event without threading state around.
static ENGINE: OnceLock<Arc<flow_canvas::Engine>> = OnceLock::new();
static CANVAS: OnceLock<Arc<flow_canvas::Canvas>> = OnceLock::new();

/// Build the canvas ONCE per process and start its worker. Called from `build_router`, so every
/// boot (including the dbfree route check) gets the same object and no second worker.
pub fn canvas_for(db: PgPool) -> Arc<flow_canvas::Canvas> {
    CANVAS
        .get_or_init(|| {
            let store: Arc<dyn flow_canvas::store::FlowStore> =
                Arc::new(flow_canvas::store_pg::PgStore::new(db.clone()));
            let host: Arc<dyn flow_canvas::host::CrmHost> =
                Arc::new(CoreSwiftHost::new(db.clone()));
            // AI (INSTALL step 3): the meaning block and the template AI setup go through
            // CoreSwift's own provider router — per account, the key the customer added.
            let ai: Arc<dyn flow_canvas::ai::AiAssistant> = Arc::new(
                flow_canvas::ai::TextModelAi::new(Arc::new(CoreSwiftTextModel { db: db.clone() })),
            );
            let integrations = flow_canvas::Integrations::new(host).with_ai(ai);
            let templates =
                flow_canvas::templates::TemplateLibrary::builtin().unwrap_or_else(|_| {
                    flow_canvas::templates::TemplateLibrary {
                        templates: Vec::new(),
                    }
                });
            // The feature is on by default (INSTALL step 6); CANVAS_ENABLED=false switches every
            // block off without a deploy. Nothing RUNS until a flow is published and turned on.
            let enabled = std::env::var("CANVAS_ENABLED")
                .map(|v| v != "false")
                .unwrap_or(true);
            let cfg = flow_canvas::EngineConfig {
                enabled,
                ..Default::default()
            };
            let canvas = Arc::new(flow_canvas::Canvas::new(
                store,
                integrations,
                cfg,
                templates,
            ));
            let _ = ENGINE.set(canvas.engine.clone());
            // THE WORKER MUST RUN UNDER CORESWIFT'S SERVICE SCOPE. The crate's own `spawn_worker`
            // starts a plain `tokio::spawn`, and a fresh task has no tenant scope here — every
            // tenant table is fail-closed for it, so every CrmHost read (the contact, the tag,
            // the task writer) answered "nothing" and every run ended "contact no longer exists"
            // (measured live 2026-12-31). This is the crate's own loop — tick every 5s, the daily
            // date check once an hour — wrapped in `spawn_service` so the reads are CoreSwift's
            // declared cross-tenant system work, the same scope the app's other workers run in.
            let worker = canvas.engine.clone();
            crate::tenant_context::spawn_service(async move {
                let mut interval = tokio::time::interval(std::time::Duration::from_secs(5));
                let mut last_date_pass: Option<chrono::DateTime<chrono::Utc>> = None;
                loop {
                    interval.tick().await;
                    if let Err(e) = worker.tick(200).await {
                        tracing::warn!(error = %e, "canvas tick failed");
                    }
                    let now = chrono::Utc::now();
                    if last_date_pass
                        .map(|t| now - t >= chrono::Duration::hours(1))
                        .unwrap_or(true)
                    {
                        last_date_pass = Some(now);
                        if let Err(e) = worker.run_date_triggers().await {
                            tracing::warn!(error = %e, "canvas date triggers failed");
                        }
                    }
                }
            });
            canvas
        })
        .clone()
}

/// Fire a canvas event. A no-op until the canvas exists, and when the feature is off — a booking or
/// a tag add can never fail because the canvas is unhappy.
pub async fn fire(tenant: Uuid, event: flow_canvas::TriggerEvent) {
    if let Some(engine) = ENGINE.get() {
        if let Err(e) = engine.handle_event(&tenant.to_string(), &event).await {
            tracing::warn!(error = ?e, "canvas event could not be handed over");
        }
    }
}

/// Fire the canvas from CoreSwift's OWN rule events (INSTALL.md step 5). `dispatch_rule_event` is the
/// one choke point every contact writer already calls, so a canvas flow starts wherever a rule
/// would have — no second event system, and no writer left out.
pub async fn fire_from_rule_event(
    tenant: Uuid,
    event_type: &str,
    entity_type: Option<&str>,
    entity_id: Option<Uuid>,
) {
    if entity_type != Some("contact") {
        return;
    }
    let Some(contact_id) = entity_id else { return };
    match event_type {
        "contact.created" | "ContactCreated" | "contact_created" => {
            fire(
                tenant,
                flow_canvas::TriggerEvent::ContactCreated {
                    contact_id: contact_id.to_string(),
                    source: None,
                },
            )
            .await;
        }
        _ => {}
    }
}

/// A tag landed on a contact: the canvas' `tag_added` start block. The tag's own name is read from
/// the row so a flow configured for a named tag matches; an unreadable name fires nothing rather
/// than firing with an empty tag that could match a flow configured for nothing.
pub async fn fire_tag_added(db: &PgPool, tenant: Uuid, contact_id: Uuid, tag_id: Uuid) {
    let Ok(Some(name)) =
        sqlx::query_scalar::<_, String>("SELECT name FROM tags WHERE id = $1 AND tenant_id = $2")
            .bind(tag_id)
            .bind(tenant)
            .fetch_optional(db)
            .await
    else {
        return;
    };
    fire(
        tenant,
        flow_canvas::TriggerEvent::TagAdded {
            contact_id: contact_id.to_string(),
            tag: name,
        },
    )
    .await;
}

/// A booking happened: the canvas' `booking` start block (Card 22, INSTALL.md step 5). Read from the
/// order's own rows so the ids are the real ones; an order with no contact (a walk-in slot) fires
/// nothing, because the canvas starts per CONTACT and there is nobody to start it for.
pub async fn fire_booking(db: &PgPool, order_id: Uuid, event: flow_canvas::nodes::BookingEvent) {
    let row: Option<(Uuid, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "SELECT tenant_id, contact_id, calendar_id FROM booking_orders WHERE id = $1",
    )
    .bind(order_id)
    .fetch_optional(db)
    .await
    .unwrap_or(None);
    let Some((tenant, Some(contact_id), Some(calendar_id))) = row else {
        return;
    };
    let first: Option<(Option<Uuid>, Option<chrono::DateTime<chrono::Utc>>)> = sqlx::query_as(
        "SELECT id, starts_at FROM booking_bookings WHERE order_id = $1 ORDER BY starts_at NULLS LAST LIMIT 1",
    )
    .bind(order_id)
    .fetch_optional(db)
    .await
    .unwrap_or(None);
    let (booking_id, starts_at) = match first {
        Some((id, at)) => (id.map(|i| i.to_string()), at),
        None => (None, None),
    };
    fire(
        tenant,
        flow_canvas::TriggerEvent::Booking {
            contact_id: contact_id.to_string(),
            calendar_id: calendar_id.to_string(),
            event,
            booking_id,
            starts_at,
        },
    )
    .await;
}

/// A deal moved stage: the canvas' `deal_stage_changed` start block (Card 22, INSTALL.md step 5).
/// Both stage ids are the real ones — the one it was in and the one it now sits in. A deal with no
/// contact fires nothing: the canvas starts per contact, and there is nobody to start it for.
pub async fn fire_deal_stage(
    tenant: Uuid,
    contact_id: Uuid,
    deal_id: Uuid,
    pipeline_id: Uuid,
    from_stage: Option<Uuid>,
    to_stage: Uuid,
) {
    fire(
        tenant,
        flow_canvas::TriggerEvent::DealStageChanged {
            contact_id: contact_id.to_string(),
            deal_id: deal_id.to_string(),
            pipeline_id: pipeline_id.to_string(),
            from_stage: from_stage.map(|s| s.to_string()),
            to_stage: to_stage.to_string(),
        },
    )
    .await;
}

/// A form submission: the canvas' `form_submitted` start block (Card 22, INSTALL.md step 5). The
/// answers become `event.answers.*`; a non-object answer payload becomes an empty one rather than
/// failing the start.
pub async fn fire_form_submitted(
    tenant: Uuid,
    contact_id: Uuid,
    form_id: Uuid,
    answers: &serde_json::Value,
) {
    let answers = answers.as_object().cloned().unwrap_or_default();
    fire(
        tenant,
        flow_canvas::TriggerEvent::FormSubmitted {
            contact_id: contact_id.to_string(),
            form_id: form_id.to_string(),
            answers,
        },
    )
    .await;
}

/// A tracked-link click: the canvas' `link_clicked` start block (Card 22, INSTALL.md step 5).
pub async fn fire_link_clicked(tenant: Uuid, contact_id: Uuid, link_id: Uuid, url: Option<String>) {
    fire(
        tenant,
        flow_canvas::TriggerEvent::LinkClicked {
            contact_id: contact_id.to_string(),
            link_id: link_id.to_string(),
            url,
        },
    )
    .await;
}

/// A lead score band move: the canvas' `score_band_changed` start block (Card 22, INSTALL.md step 5).
pub async fn fire_score_band(tenant: Uuid, contact_id: Uuid, from: Option<String>, to: String) {
    fire(
        tenant,
        flow_canvas::TriggerEvent::ScoreBandChanged {
            contact_id: contact_id.to_string(),
            from,
            to,
        },
    )
    .await;
}

/// THE "REBOOKED" TAG (Duet decision 2026-12-29, David): when a contact books AGAIN — an earlier
/// booking order already exists for this contact in this account — CoreSwift adds the tag
/// "rebooked" itself, once per contact (the unique assignment row makes a second add a no-op).
/// The no-show template's two-days-later check and any other automation can then read the tag.
/// Runs on a confirmed booking; a failure is logged, never bubbled into the booking path.
pub async fn mark_rebooked(db: &PgPool, order_id: Uuid) {
    let row: Option<(Uuid, Option<Uuid>)> =
        sqlx::query_as("SELECT tenant_id, contact_id FROM booking_orders WHERE id = $1")
            .bind(order_id)
            .fetch_optional(db)
            .await
            .unwrap_or(None);
    let Some((tenant, Some(contact))) = row else {
        return;
    };
    // An earlier order for the same contact — any status — means this is a second booking.
    let earlier: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM booking_orders other \
          WHERE other.tenant_id = $1 AND other.contact_id = $2 AND other.id <> $3 \
            AND other.created_at <= (SELECT created_at FROM booking_orders WHERE id = $3))",
    )
    .bind(tenant)
    .bind(contact)
    .bind(order_id)
    .fetch_one(db)
    .await
    .unwrap_or(false);
    if !earlier {
        return;
    }
    let host = CoreSwiftHost::new(db.clone());
    let tag_id = match host.tag_id(tenant, "rebooked").await {
        Ok(id) => id,
        Err(e) => {
            tracing::warn!(order = %order_id, error = %e.message, "the rebooked tag could not be created");
            return;
        }
    };
    let inserted = sqlx::query(
        "INSERT INTO tag_assignments (id, tag_id, entity_type, entity_id, tenant_id) \
         VALUES ($1, $2, 'contact', $3, $4) \
         ON CONFLICT (tag_id, entity_type, entity_id, tenant_id) DO NOTHING",
    )
    .bind(Uuid::new_v4())
    .bind(tag_id)
    .bind(contact)
    .bind(tenant)
    .execute(db)
    .await
    .map(|r| r.rows_affected())
    .unwrap_or(0);
    if inserted > 0 {
        // The tag itself is an event, so a flow that starts on "rebooked" runs too.
        fire_tag_added(db, tenant, contact, tag_id).await;
    }
}

/// PUT THE OLD RULES ON THE CANVAS (Card 22, INSTALL.md step 6) — the account's own rule list
/// (`automation_rules`) mapped into the crate's `LegacyRule` shape and imported by
/// `flow_canvas::import::import_rules`. A rule whose start or action the canvas has no block for
/// yet answers `draft` with a plain sentence and is NOT imported: the old rule keeps running until
/// a person rebuilds it on the canvas. A rule that imports cleanly has its old row switched off
/// straight away, so nothing ever runs twice; importing twice is safe because the crate keys a
/// flow by its legacy rule id. Only the tenant's own rules are read.
pub async fn import_legacy_rules(
    db: &PgPool,
    tenant: Uuid,
    user: Option<Uuid>,
) -> Result<Vec<flow_canvas::import::ImportResult>, String> {
    use flow_canvas::import::{import_rules, ImportOptions, ImportResult, LegacyRule, LegacyStep};
    use flow_canvas::store::FlowStore;
    use flow_canvas::validate::{Issue, Severity};
    use std::sync::Arc;

    let rows: Vec<(
        Uuid,
        String,
        String,
        serde_json::Value,
        String,
        serde_json::Value,
        bool,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT id, name, trigger_type, trigger_config, action_type, action_config, is_active, \
                automation_type \
           FROM automation_rules WHERE tenant_id = $1 ORDER BY created_at",
    )
    .bind(tenant)
    .fetch_all(db)
    .await
    .map_err(|e| format!("could not read the rule list: {e}"))?;

    let host = CoreSwiftHost::new(db.clone());
    // The tag name for a rule that stored a tag id (or a bare name).
    async fn tag_name(
        host: &CoreSwiftHost,
        tenant: Uuid,
        cfg: &serde_json::Value,
    ) -> Option<String> {
        for key in ["tag", "tag_name", "tagName"] {
            if let Some(s) = cfg
                .get(key)
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(s.to_string());
            }
        }
        if let Some(id) = cfg
            .get("tag_id")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok())
        {
            if let Ok(name) = sqlx::query_scalar::<_, String>(
                "SELECT name FROM tags WHERE id = $1 AND tenant_id = $2",
            )
            .bind(id)
            .bind(tenant)
            .fetch_optional(&host.db)
            .await
            {
                return name;
            }
        }
        None
    }
    fn s(cfg: &serde_json::Value, keys: &[&str]) -> Option<String> {
        keys.iter()
            .find_map(|k| cfg.get(*k).and_then(|v| v.as_str()).map(str::trim))
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    }

    let mut rules: Vec<LegacyRule> = Vec::new();
    let mut results: Vec<ImportResult> = Vec::new();
    for (
        id,
        name,
        trigger_type,
        trigger_config,
        action_type,
        action_config,
        active,
        automation_type,
    ) in rows
    {
        // --- the start block ---
        let trigger = match trigger_type.as_str() {
            "TagAdded" | "tag.assigned" => match tag_name(&host, tenant, &trigger_config).await {
                Some(tag) => flow_canvas::nodes::NodeKind::TagAdded { tag },
                None => {
                    results.push(ImportResult {
                        rule_id: id.to_string(),
                        flow_id: None,
                        state: "draft".into(),
                        enabled: false,
                        already_imported: false,
                        issues: vec![Issue {
                            severity: Severity::Error,
                            code: "legacy_unmapped".into(),
                            message: format!(
                                "\"{name}\" starts on a tag the rule no longer names. Pick its tag on the canvas; the old rule keeps running until you do."
                            ),
                            node_id: None,
                            edge_id: None,
                        }],
                    });
                    continue;
                }
            },
            "contact.created" | "ContactCreated" => flow_canvas::nodes::NodeKind::ContactCreated {
                source: s(&trigger_config, &["source"]),
            },
            "StageChanged" | "stage.changed" => flow_canvas::nodes::NodeKind::DealStageChanged {
                pipeline_id: s(&trigger_config, &["pipeline_id"]),
                to_stage: s(&trigger_config, &["to_stage", "stage_id"]),
            },
            "LinkClicked" | "link.clicked" => flow_canvas::nodes::NodeKind::LinkClicked {
                link_id: s(&trigger_config, &["link_id"]),
            },
            "ScoreChanged" => flow_canvas::nodes::NodeKind::ScoreBandChanged {
                band: s(&trigger_config, &["band", "category"]),
            },
            "AppointmentBooked" | "BookingRescheduled" | "BookingCanceled" | "BookingNoShow"
            | "BookingCompleted" => {
                let event = match trigger_type.as_str() {
                    "BookingRescheduled" => flow_canvas::nodes::BookingEvent::Rescheduled,
                    "BookingCanceled" => flow_canvas::nodes::BookingEvent::Cancelled,
                    "BookingNoShow" => flow_canvas::nodes::BookingEvent::NoShow,
                    "BookingCompleted" => flow_canvas::nodes::BookingEvent::Completed,
                    _ => flow_canvas::nodes::BookingEvent::Booked,
                };
                flow_canvas::nodes::NodeKind::Booking {
                    calendar_id: s(&trigger_config, &["calendar_id"]),
                    event,
                }
            }
            other => {
                results.push(ImportResult {
                    rule_id: id.to_string(),
                    flow_id: None,
                    state: "draft".into(),
                    enabled: false,
                    already_imported: false,
                    issues: vec![Issue {
                        severity: Severity::Error,
                        code: "legacy_unmapped".into(),
                        message: format!(
                            "\"{name}\" starts on a trigger the canvas has no start block for yet ({other}). Rebuild it on the canvas; the old rule keeps running."
                        ),
                        node_id: None,
                        edge_id: None,
                    }],
                });
                continue;
            }
        };

        // --- the action block ---
        let action = match action_type.as_str() {
            "AddTag" => match tag_name(&host, tenant, &action_config).await {
                Some(tag) => flow_canvas::nodes::NodeKind::AddTag { tag },
                None => {
                    results.push(ImportResult {
                        rule_id: id.to_string(),
                        flow_id: None,
                        state: "draft".into(),
                        enabled: false,
                        already_imported: false,
                        issues: vec![Issue {
                            severity: Severity::Error,
                            code: "legacy_unmapped".into(),
                            message: format!("\"{name}\" adds a tag the rule no longer names. Pick the tag on the canvas; the old rule keeps running."),
                            node_id: None,
                            edge_id: None,
                        }],
                    });
                    continue;
                }
            },
            "RemoveTag" => match tag_name(&host, tenant, &action_config).await {
                Some(tag) => flow_canvas::nodes::NodeKind::RemoveTag { tag },
                None => {
                    results.push(ImportResult {
                        rule_id: id.to_string(),
                        flow_id: None,
                        state: "draft".into(),
                        enabled: false,
                        already_imported: false,
                        issues: vec![Issue {
                            severity: Severity::Error,
                            code: "legacy_unmapped".into(),
                            message: format!("\"{name}\" removes a tag the rule no longer names. Pick the tag on the canvas; the old rule keeps running."),
                            node_id: None,
                            edge_id: None,
                        }],
                    });
                    continue;
                }
            },
            "send_email" => flow_canvas::nodes::NodeKind::SendEmail {
                subject: s(&action_config, &["subject"]).unwrap_or_default(),
                body: s(&action_config, &["body", "message", "text"]).unwrap_or_default(),
                from_name: s(&action_config, &["from_name"]),
                template_id: s(&action_config, &["template_id"]),
                marketing: false,
            },
            "MovePipeline" | "pipeline.move" => match (
                s(&action_config, &["pipeline_id"]),
                s(&action_config, &["stage_id"]),
            ) {
                (Some(pipeline_id), Some(stage_id)) => {
                    flow_canvas::nodes::NodeKind::MoveDealStage {
                        pipeline_id,
                        stage_id,
                    }
                }
                _ => {
                    results.push(ImportResult {
                        rule_id: id.to_string(),
                        flow_id: None,
                        state: "draft".into(),
                        enabled: false,
                        already_imported: false,
                        issues: vec![Issue {
                            severity: Severity::Error,
                            code: "legacy_unmapped".into(),
                            message: format!("\"{name}\" moves a deal but names no pipeline and stage. Set them on the canvas; the old rule keeps running."),
                            node_id: None,
                            edge_id: None,
                        }],
                    });
                    continue;
                }
            },
            "Webhook" => match s(&action_config, &["url"]) {
                Some(url) => flow_canvas::nodes::NodeKind::Webhook {
                    url,
                    method: s(&action_config, &["method"]).unwrap_or_else(|| "POST".into()),
                    body: s(&action_config, &["body", "payload"]),
                },
                None => {
                    results.push(ImportResult {
                        rule_id: id.to_string(),
                        flow_id: None,
                        state: "draft".into(),
                        enabled: false,
                        already_imported: false,
                        issues: vec![Issue {
                            severity: Severity::Error,
                            code: "legacy_unmapped".into(),
                            message: format!("\"{name}\" calls a webhook with no address. Add the address on the canvas; the old rule keeps running."),
                            node_id: None,
                            edge_id: None,
                        }],
                    });
                    continue;
                }
            },
            "NotifyUser" => flow_canvas::nodes::NodeKind::NotifyTeam {
                message: s(&action_config, &["message", "text", "body"])
                    .unwrap_or_else(|| "A contact matched an automation.".into()),
                notify_owner: true,
                user_ids: Vec::new(),
            },
            "CreateTask" | "create_task" => flow_canvas::nodes::NodeKind::CreateTask {
                title: s(&action_config, &["title", "name"]).unwrap_or_else(|| "Follow up".into()),
                due_in_hours: action_config
                    .get("due_in_hours")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as u32),
                assign_to: s(&action_config, &["assign_to", "user_id"]),
            },
            other => {
                results.push(ImportResult {
                    rule_id: id.to_string(),
                    flow_id: None,
                    state: "draft".into(),
                    enabled: false,
                    already_imported: false,
                    issues: vec![Issue {
                        severity: Severity::Error,
                        code: "legacy_unmapped".into(),
                        message: format!(
                            "\"{name}\" does something the canvas has no block for yet ({other}). Rebuild it on the canvas; the old rule keeps running."
                        ),
                        node_id: None,
                        edge_id: None,
                    }],
                });
                continue;
            }
        };

        let delay = trigger_config
            .get("delay_minutes")
            .and_then(|v| v.as_i64())
            .filter(|v| *v > 0)
            .map(|v| v as u32)
            .unwrap_or(0);
        rules.push(LegacyRule {
            id: id.to_string(),
            name,
            active,
            automation_type,
            trigger,
            conditions: Vec::new(),
            match_all: true,
            actions: vec![LegacyStep {
                delay_minutes: delay,
                action,
            }],
        });
    }

    let store: Arc<dyn FlowStore> = Arc::new(flow_canvas::store_pg::PgStore::new(db.clone()));
    let imported = import_rules(
        store.as_ref(),
        &tenant.to_string(),
        &rules,
        &ImportOptions::default(),
        user.map(|u| u.to_string()),
    )
    .await
    .map_err(|e| format!("the canvas could not take the rules: {e:?}"))?;
    for r in imported {
        // Only when the canvas now OWNS the rule: published and switched on. A draft leaves the
        // old rule running.
        if r.state == "published" && r.enabled {
            if let Ok(rule_id) = Uuid::parse_str(&r.rule_id) {
                if let Err(e) = sqlx::query(
                    "UPDATE automation_rules SET is_active = false, updated_at = NOW() \
                      WHERE id = $1 AND tenant_id = $2",
                )
                .bind(rule_id)
                .bind(tenant)
                .execute(db)
                .await
                {
                    tracing::warn!(rule = %rule_id, error = %e, "the old rule could not be switched off; switching the canvas copy off too so nothing runs twice");
                    if let Some(flow_id) = r.flow_id {
                        let _ =
                            sqlx::query("UPDATE canvas_flows SET enabled = false WHERE id = $1")
                                .bind(flow_id)
                                .execute(db)
                                .await;
                    }
                }
            }
        }
        results.push(r);
    }
    // Keep the old-rule answers first, in the same order the rule list was read.
    Ok(results)
}

/// CoreSwift's OWN AI router as the canvas' text model (Card 22, INSTALL.md step 3): the "branch
/// by meaning" block and the template AI setup read this account's provider chain — the same one
/// every other AI surface in the app uses (Integration → Provider keys). A tenant with no model
/// key gets the router's own plain sentence, and the meaning block falls back to its "unsure"
/// branch rather than stalling the run.
pub struct CoreSwiftTextModel {
    pub db: PgPool,
}

#[async_trait]
impl flow_canvas::ai::TextModel for CoreSwiftTextModel {
    async fn complete(&self, tenant: &str, system: &str, prompt: &str) -> HostResult<String> {
        let tenant_id = tid(tenant)?;
        crate::ai::router::route_to_llm_tracked(
            &self.db,
            tenant_id,
            "automation_canvas",
            "deepseek",
            system,
            prompt,
        )
        .await
        .map_err(|e| HostError::retryable(format!("model: {e}")))
    }
}

/// Put the caller in the request as the canvas wants them: the workspace and the person, taken from
/// the session the app's own auth middleware already verified — never from a request body.
pub async fn canvas_user_mw(
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if let Some(claims) = req.extensions().get::<crate::auth::Claims>().cloned() {
        if let (Ok(tenant), Ok(user)) = (Uuid::parse_str(&claims.aid), Uuid::parse_str(&claims.sub))
        {
            let admin = crate::auth::middleware::is_account_admin(&claims.role)
                || claims.role == "impersonated";
            req.extensions_mut().insert(flow_canvas::api::CanvasUser {
                tenant_id: tenant.to_string(),
                user_id: user.to_string(),
                can_edit: admin,
                is_admin: admin,
            });
        }
    }
    next.run(req).await
}
