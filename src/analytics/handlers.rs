use crate::auth::Claims;
use crate::errors::ApiResult;
use crate::AppState;
use axum::{
    extract::{Extension, Json, State},
    response::IntoResponse,
};
use serde_json::json;
use uuid::Uuid;

pub async fn pipeline_stats(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| crate::errors::AppError::Unauthorized)?;
    let pipelines = sqlx::query_as::<_,(Uuid,String,i64)>("SELECT p.id, p.name, COUNT(o.id) FROM pipelines p LEFT JOIN opportunities o ON o.pipeline_id=p.id AND o.tenant_id=p.tenant_id WHERE p.tenant_id=$1 AND p.is_active=true GROUP BY p.id,p.name ORDER BY p.name")
        .bind(t).fetch_all(&s.db).await?;
    let mut data = Vec::new();
    for (id, name, total) in &pipelines {
        // `opportunities` HAS NO `status` COLUMN — the won/lost facts are the booleans `is_won`
        // and `is_lost`, the pair the Pipelines screen counts (`pipelines::handlers`). The old SQL
        // named a column that does not exist, so PostgreSQL refused the statement on EVERY call and
        // `unwrap_or(0)` turned the refusal into a confident zero: the Analytics tab showed won=0 /
        // lost=0 for every pipeline and reported a won deal as still open. One query, its error
        // propagated (a failed count is a 500 the caller can see, never a fabricated 0).
        let (won, lost): (i64, i64) = sqlx::query_as(
            "SELECT COUNT(*) FILTER (WHERE is_won)::bigint, COUNT(*) FILTER (WHERE is_lost)::bigint FROM opportunities WHERE pipeline_id=$1 AND tenant_id=$2",
        )
        .bind(id)
        .bind(t)
        .fetch_one(&s.db)
        .await?;
        data.push(json!({"pipeline_id": id, "pipeline_name": name, "total": total, "won": won, "lost": lost, "open": total - won - lost}));
    }
    Ok(Json(json!({"pipelines": data})))
}

pub async fn score_distribution(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| crate::errors::AppError::Unauthorized)?;
    let d = sqlx::query_as::<_,(String,i64)>("SELECT category, COUNT(*) FROM scores WHERE tenant_id=$1 GROUP BY category ORDER BY category").bind(t).fetch_all(&s.db).await?;
    let tot: i64 = d.iter().map(|(_, c)| c).sum();
    Ok(Json(json!({"distribution": d, "total": tot})))
}

pub async fn tag_usage(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| crate::errors::AppError::Unauthorized)?;
    // A tag's usage count must not include assignments whose contact was deleted: `entity_id` is
    // polymorphic and unfk'd, so a leftover row would inflate this analytics number exactly like it
    // used to inflate the Tags screen (kanban t_7a54cc6a). Non-contact assignments are still counted
    // as-is — they cannot point at a deleted contact.
    Ok(Json(
        json!({"tags": sqlx::query_as::<_,(Uuid,String,String,i64)>(
        "SELECT t.id,t.name,COALESCE(tc.name,'Uncategorized'),COUNT(ta.id) FROM tags t LEFT JOIN tag_categories tc ON tc.id=t.category_id LEFT JOIN tag_assignments ta ON ta.tag_id=t.id AND ta.tenant_id=t.tenant_id AND (ta.entity_type<>'contact' OR EXISTS(SELECT 1 FROM contacts c WHERE c.id=ta.entity_id AND c.tenant_id=ta.tenant_id)) WHERE t.tenant_id=$1 AND t.is_active=true GROUP BY t.id,t.name,tc.name ORDER BY count DESC")
        .bind(t).fetch_all(&s.db).await?}),
    ))
}

pub async fn contact_stats(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| crate::errors::AppError::Unauthorized)?;
    let total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM contacts WHERE tenant_id=$1 AND is_active=true")
            .bind(t)
            .fetch_one(&s.db)
            .await
            .unwrap_or(0);
    let with_opps: i64 = sqlx::query_scalar("SELECT COUNT(DISTINCT contact_id) FROM opportunities WHERE tenant_id=$1 AND contact_id IS NOT NULL").bind(t).fetch_one(&s.db).await.unwrap_or(0);
    // "contacts with tags" counts CONTACTS, so an assignment whose contact was deleted must not count:
    // `entity_id` is polymorphic with no FK, so leftovers survived contact deletes and inflated this
    // percentage (kanban t_7a54cc6a — 139 of 157 rows were such leftovers).
    let with_tags: i64 = sqlx::query_scalar("SELECT COUNT(DISTINCT ta.entity_id) FROM tag_assignments ta JOIN contacts c ON c.id=ta.entity_id AND c.tenant_id=ta.tenant_id WHERE ta.tenant_id=$1 AND ta.entity_type='contact'").bind(t).fetch_one(&s.db).await.unwrap_or(0);
    let pct = if total > 0 {
        (with_tags as f64 / total as f64 * 100.0 * 100.0).round() / 100.0
    } else {
        0.0
    };
    Ok(Json(
        json!({"total_contacts": total, "contacts_with_opportunities": with_opps, "contacts_with_tags": with_tags, "tagged_percentage": pct}),
    ))
}

/// `GET /api/v1/analytics/automations` — what each automation and each sequence actually did
/// (kanban t_21b29b36).
///
/// Two collections, because "automation" in this product is two engines: a RULE (`automation_rules`)
/// reacts to an event, and a SEQUENCE (`email_campaigns`) walks a person through steps. A CEO that
/// builds a vocabulary over the API then needs to see whether the work it wired up produced anything,
/// so the numbers here are the ones the console's own screens count — execution_count, the delayed
/// actions a rule scheduled, and the enrolment states a sequence left behind.
///
/// Honest vocabulary: `goal_exits` are enrolments the product STOPPED because the person did the
/// thing the sequence was for (replied, booked) — not a delivery refusal, which the runner writes
/// into `stop_reason` with its own sentence. `conversion_pct` counts completed + goal exits over
/// everyone ever enrolled. `opt_out_rate` counts that sequence's suppressions over the same base.
/// Every count is tenant-scoped at the statement, so a foreign key sees nothing.
pub async fn automation_performance(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| crate::errors::AppError::Unauthorized)?;
    use sqlx::Row;

    // Rules: what fired, and what it scheduled. `touched` is distinct people/objects the rule acted
    // on; `scheduled` / `completed` are its delayed actions; a rule with executions but no delayed
    // actions did its work inline (a tag move, a list add).
    let rule_rows = sqlx::query(
        "SELECT r.id, r.name, r.trigger_type, r.action_type, r.is_active,
                r.execution_count::bigint AS executions, r.last_executed_at,
                (SELECT count(DISTINCT d.entity_id) FROM delayed_actions d
                  WHERE d.source_rule_id = r.id AND d.tenant_id = r.tenant_id) AS touched,
                (SELECT count(*) FROM delayed_actions d
                  WHERE d.source_rule_id = r.id AND d.tenant_id = r.tenant_id) AS scheduled,
                (SELECT count(*) FROM delayed_actions d
                  WHERE d.source_rule_id = r.id AND d.tenant_id = r.tenant_id AND d.executed) AS completed
           FROM automation_rules r
          WHERE r.tenant_id = $1
          ORDER BY r.execution_count DESC, r.name",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;

    let mut channels = serde_json::Map::new();
    let mut rules = Vec::new();
    for r in &rule_rows {
        let action_type: String = r.get("action_type");
        // The channel a rule works in is its action's transport, read from the engine's own
        // vocabulary: `send_email` posts mail, anything sms posts a text, the rest is in-app work.
        let lowered = action_type.to_lowercase();
        let channel = if lowered.contains("email") {
            "email"
        } else if lowered.contains("sms") || lowered.contains("text") {
            "sms"
        } else {
            "internal"
        };
        let slot = channels
            .entry(channel.to_string())
            .or_insert_with(|| json!(0));
        if let Some(n) = slot.as_i64() {
            *slot = json!(n + 1);
        }
        rules.push(json!({
            "id": r.get::<Uuid, _>("id"),
            "name": r.get::<String, _>("name"),
            "trigger_type": r.get::<String, _>("trigger_type"),
            "action_type": action_type,
            "channel": channel,
            "is_active": r.get::<bool, _>("is_active"),
            "executions": r.get::<i64, _>("executions"),
            "last_executed_at": r.get::<Option<chrono::DateTime<chrono::Utc>>, _>("last_executed_at"),
            "touched": r.get::<Option<i64>, _>("touched"),
            "scheduled": r.get::<Option<i64>, _>("scheduled"),
            "completed": r.get::<Option<i64>, _>("completed"),
        }));
    }

    // Sequences: enrolment states, the goal exits, and the opt-outs, per campaign.
    let seq_rows = sqlx::query(
        "SELECT c.id, c.name, c.status,
                count(e.id) FILTER (WHERE e.entity_type = 'contact'
                     AND (e.entity_id IN (SELECT id FROM contacts ct WHERE ct.tenant_id = c.tenant_id)))::bigint AS enrolled,
                count(e.id) FILTER (WHERE e.status = 'active')::bigint AS active,
                count(e.id) FILTER (WHERE e.status = 'completed')::bigint AS completed,
                count(e.id) FILTER (WHERE e.status = 'stopped'
                     AND coalesce(e.stop_reason, '') IN ('replied', 'booking_confirmed', 'purchase'))::bigint AS goal_exits,
                count(e.id) FILTER (WHERE e.status = 'stopped'
                     AND coalesce(e.stop_reason, '') = 'replied')::bigint AS replied,
                count(e.id) FILTER (WHERE e.status = 'unsubscribed')::bigint AS unsubscribed,
                (SELECT count(*) FROM email_campaign_optouts o
                  WHERE o.campaign_id = c.id AND o.tenant_id = c.tenant_id)::bigint AS opt_outs
           FROM email_campaigns c
           LEFT JOIN email_campaign_enrollments e ON e.campaign_id = c.id
          WHERE c.tenant_id = $1
          GROUP BY c.id, c.name, c.status
          ORDER BY c.name",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;

    // Channel split per sequence: the messages actually handed to the transport for the people
    // inside it, counted per channel. One query for the whole workspace, grouped by campaign.
    let channel_rows = sqlx::query(
        "SELECT e.campaign_id, o.channel, count(*)::bigint AS n
           FROM email_campaign_enrollments e
           JOIN email_campaigns c ON c.id = e.campaign_id AND c.tenant_id = $1
           JOIN outbound_messages o ON o.contact_id = e.entity_id AND o.tenant_id = $1
          WHERE e.entity_type = 'contact'
            AND o.template_data->>'campaign_id' = e.campaign_id::text
          GROUP BY e.campaign_id, o.channel",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;
    let mut split: std::collections::HashMap<Uuid, serde_json::Map<String, serde_json::Value>> =
        std::collections::HashMap::new();
    for row in &channel_rows {
        let id: Uuid = row.get("campaign_id");
        let channel: String = row.get("channel");
        let n: i64 = row.get("n");
        split.entry(id).or_default().insert(channel, json!(n));
    }

    // Email engagement and SMS volume per sequence (spec D: "email CTR vs SMS reply"). Counts come
    // from the outbound rows the runner actually wrote, keyed by the campaign_id it stamped on them.
    let engage_rows = sqlx::query(
        "SELECT o.template_data->>'campaign_id' AS cid,
                count(*) FILTER (WHERE o.channel = 'email')::bigint AS email_sent,
                count(*) FILTER (WHERE o.channel = 'email' AND o.opened_at IS NOT NULL)::bigint AS opens,
                count(*) FILTER (WHERE o.channel = 'email' AND o.clicked_at IS NOT NULL)::bigint AS clicks,
                count(*) FILTER (WHERE o.channel = 'sms')::bigint AS sms_sent
           FROM outbound_messages o
          WHERE o.tenant_id = $1 AND jsonb_exists(o.template_data, 'campaign_id')
          GROUP BY 1",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;
    let mut engage: std::collections::HashMap<String, (i64, i64, i64, i64)> =
        std::collections::HashMap::new();
    for row in &engage_rows {
        let cid: Option<String> = row.get("cid");
        if let Some(cid) = cid {
            engage.insert(
                cid,
                (
                    row.get::<Option<i64>, _>("email_sent").unwrap_or(0),
                    row.get::<Option<i64>, _>("opens").unwrap_or(0),
                    row.get::<Option<i64>, _>("clicks").unwrap_or(0),
                    row.get::<Option<i64>, _>("sms_sent").unwrap_or(0),
                ),
            );
        }
    }
    // SMS replies are recorded by the event inbox when a door reports one (sms.replied, with the
    // sequence in the payload). A workspace that never reports one honestly shows zero.
    let sms_reply_rows = sqlx::query(
        "SELECT payload->>'campaign_id' AS cid, count(*)::bigint AS n
           FROM sequence_events
          WHERE tenant_id = $1 AND event_name IN ('sms.reply', 'sms.replied', 'reply.sms')
            AND jsonb_exists(payload, 'campaign_id')
          GROUP BY 1",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;
    let mut sms_replies: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for row in &sms_reply_rows {
        if let Some(cid) = row.get::<Option<String>, _>("cid") {
            sms_replies.insert(cid, row.get::<Option<i64>, _>("n").unwrap_or(0));
        }
    }

    let mut sequences = Vec::new();
    for r in &seq_rows {
        let id: Uuid = r.get("id");
        let enrolled: i64 = r.get::<Option<i64>, _>("enrolled").unwrap_or(0);
        let completed: i64 = r.get::<Option<i64>, _>("completed").unwrap_or(0);
        let goal_exits: i64 = r.get::<Option<i64>, _>("goal_exits").unwrap_or(0);
        let opt_outs: i64 = r.get::<Option<i64>, _>("opt_outs").unwrap_or(0);
        let pct = |n: i64| {
            if enrolled > 0 {
                (n as f64 / enrolled as f64 * 10000.0).round() / 100.0
            } else {
                0.0
            }
        };
        let (email_sent, opens, clicks, sms_sent) =
            engage.get(&id.to_string()).copied().unwrap_or((0, 0, 0, 0));
        let rate = |n: i64, d: i64| {
            if d > 0 {
                (n as f64 / d as f64 * 10000.0).round() / 100.0
            } else {
                0.0
            }
        };
        sequences.push(json!({
            "id": id,
            "name": r.get::<String, _>("name"),
            "status": r.get::<String, _>("status"),
            "enrolled": enrolled,
            "active": r.get::<Option<i64>, _>("active").unwrap_or(0),
            "completed": completed,
            "goal_exits": goal_exits,
            "replied": r.get::<Option<i64>, _>("replied").unwrap_or(0),
            "unsubscribed": r.get::<Option<i64>, _>("unsubscribed").unwrap_or(0),
            "conversion_pct": pct(completed + goal_exits),
            "opt_outs": opt_outs,
            "opt_out_rate": pct(opt_outs),
            "channels": split.get(&id).cloned().unwrap_or_default(),
            // Spec D: email CTR vs SMS reply, both from real rows.
            "email_sent": email_sent,
            "email_opens": opens,
            "email_clicks": clicks,
            "email_ctr_pct": rate(clicks, email_sent),
            "email_open_pct": rate(opens, email_sent),
            "sms_sent": sms_sent,
            "sms_replies": sms_replies.get(&id.to_string()).copied().unwrap_or(0),
        }));
    }

    Ok(Json(json!({
        "rules": rules,
        "sequences": sequences,
        "rule_channels": channels,
    })))
}

/// `GET /api/v1/analytics/attribution` — revenue per sequence, where the source event carries a value
/// (kanban t_21b29b36).
///
/// The source event is the attribution captured with the contact (`contact_attribution.utm_campaign`
/// names the sequence that carried them in), and the value is the deal's own `value`. Only deals with
/// a value at or above zero are counted — a row without a value is not revenue and would silently
/// drag an average to zero. Currency is part of the grouping: adding dollars to euros would be a
/// worse answer than two rows.
pub async fn attribution(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| crate::errors::AppError::Unauthorized)?;
    use sqlx::Row;
    let rows = sqlx::query(
        "SELECT coalesce(nullif(a.utm_campaign, ''), '(direct)') AS sequence,
                coalesce(o.currency, '') AS currency,
                c.id AS campaign_id,
                count(DISTINCT o.id)::bigint AS deals,
                count(DISTINCT o.id) FILTER (WHERE o.is_won)::bigint AS won_deals,
                coalesce(sum(o.value), 0)::float8 AS value_total,
                coalesce(sum(o.value) FILTER (WHERE o.is_won), 0)::float8 AS value_won
           FROM contact_attribution a
           JOIN opportunities o
             ON o.contact_id = a.contact_id AND o.tenant_id = a.tenant_id
            AND o.value IS NOT NULL AND o.value >= 0
           LEFT JOIN email_campaigns c
             ON c.tenant_id = a.tenant_id
            AND c.name = coalesce(nullif(a.utm_campaign, ''), '')
          WHERE a.tenant_id = $1
          GROUP BY 1, 2, 3
          ORDER BY value_won DESC, value_total DESC",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;
    let sequences: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            json!({
                "sequence": r.get::<String, _>("sequence"),
                "campaign_id": r.get::<Option<Uuid>, _>("campaign_id"),
                "currency": r.get::<String, _>("currency"),
                "deals": r.get::<Option<i64>, _>("deals").unwrap_or(0),
                "won_deals": r.get::<Option<i64>, _>("won_deals").unwrap_or(0),
                "value_total": r.get::<Option<f64>, _>("value_total").unwrap_or(0.0),
                "value_won": r.get::<Option<f64>, _>("value_won").unwrap_or(0.0),
            })
        })
        .collect();
    Ok(Json(json!({ "sequences": sequences })))
}
