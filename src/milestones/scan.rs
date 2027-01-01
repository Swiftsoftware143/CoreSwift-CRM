//! The clock side of milestones: facts that become true while nobody is writing anything (a reorder date
//! is near, a deal has gone quiet), and facts many doors write (a ticket closed, a quote sent).
//!
//! NEVER BACKWARDS. Every query asks for things that became true AFTER the rule was turned on
//! (`automation_rules.activated_at`). Turning on "quiet for 60 days" enrols the person who reaches 60
//! days tomorrow, not everyone who passed it last year.

use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::service::{playbooks, rules_for, start, Event};
use crate::automation::models::AutomationRule;
use crate::win_back::service::winback_signal;

const LIMIT: i64 = 200;

/// One pass over every account. Called each minute; a rule that finds nothing costs one query.
pub async fn run(db: &PgPool) {
    let events = [
        "quote_sent",
        "ticket_closed",
        "setup_finished",
        "goal_reached",
        "joined",
        "deal_stalled",
        "reorder_due",
        "contract_ending",
        "usage_drop",
        "quiet",
        "quiet_180",
        "one_year",
    ];
    for event in events {
        let rules = match rules_for(db, None, event).await {
            Ok(r) => r,
            Err(e) => {
                tracing::error!(event, error = %e, "milestones: rules could not be read");
                continue;
            }
        };
        for (rule, since) in rules {
            match find(db, &rule, since, event).await {
                Ok(found) => {
                    for ev in found {
                        if let Err(e) = start(db, &rule, &ev).await {
                            tracing::warn!(rule = %rule.id, event, error = %e, "milestone could not start");
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(rule = %rule.id, event, error = %e, "milestone scan failed")
                }
            }
        }
    }
    // A stop rule or a pause can cancel every waiting step from outside; the run ends with them.
    if let Err(e) = sqlx::query(
        "UPDATE milestone_runs r SET status = 'stopped', ended_at = now(), stop_reason = COALESCE(
                (SELECT d.result->>'reason' FROM delayed_actions d WHERE d.tenant_id = r.tenant_id AND d.source_rule_id = r.rule_id
                    AND d.action_config->>'run_id' = r.id::text AND d.cancelled ORDER BY d.updated_at DESC LIMIT 1), 'nothing left to do')
          WHERE r.status = 'running' AND r.started_at < now() - interval '2 minutes' AND NOT EXISTS (SELECT 1 FROM delayed_actions d WHERE d.tenant_id = r.tenant_id
                AND d.source_rule_id = r.rule_id AND d.action_config->>'run_id' = r.id::text AND NOT d.executed AND NOT d.cancelled)",
    )
    .execute(db)
    .await
    {
        tracing::warn!(error = %e, "milestones: finished runs were not tidied");
    }
}

type Who = (Uuid, DateTime<Utc>);

pub async fn find(
    db: &PgPool,
    rule: &AutomationRule,
    since: DateTime<Utc>,
    event: &str,
) -> Result<Vec<Event>, sqlx::Error> {
    let (t, cfg) = (rule.tenant_id, &rule.trigger_config);
    let num = |k: &str, d: i64| {
        cfg[k]
            .as_i64()
            .filter(|n| (1..=3650).contains(n))
            .unwrap_or(d) as i32
    };
    // The names are the playbook's own, so an Event can carry a 'static str.
    let name = playbooks()
        .iter()
        .flat_map(|p| p.steps.iter())
        .map(|s| s.on.as_str())
        .find(|n| *n == event)
        .unwrap_or("");
    Ok(match event {
        "quote_sent" => {
            let rows: Vec<(Uuid, Uuid, Option<Uuid>, String, String, DateTime<Utc>, String)> = sqlx::query_as(
                "SELECT q.id, q.contact_id, q.deal_id, q.public_code, q.quote_number, q.sent_at,
                        trim(to_char(q.total_cents / 100.0, 'FM999,999,999,990.00')) || ' ' || q.currency
                   FROM quotes q WHERE q.tenant_id = $1 AND q.sent_at >= $2 AND q.status IN ('sent', 'viewed')
                    AND NOT EXISTS (SELECT 1 FROM milestone_runs r WHERE r.rule_id = $3 AND r.event_key = 'quote:' || q.id) ORDER BY q.sent_at LIMIT $4",
            )
            .bind(t).bind(since).bind(rule.id).bind(LIMIT).fetch_all(db).await?;
            rows.into_iter().map(|(id, c, d, code, n, at, total)| Event {
                name, key: format!("quote:{id}"), contact: Some(c), deal: d, at: Some(at),
                context: json!({ "quote_id": id, "quote_code": code, "quote_number": n, "quote_total": total }), ..Default::default() }).collect()
        }
        "ticket_closed" => {
            let rows: Vec<(Uuid, Uuid, DateTime<Utc>)> = sqlx::query_as(
                "SELECT k.id, k.contact_id, k.solved_at FROM tickets k WHERE k.tenant_id = $1 AND k.solved_at >= $2 AND k.status IN ('solved', 'closed')
                    AND k.contact_id IS NOT NULL AND k.merged_into_id IS NULL AND k.parent_id IS NULL AND k.source <> 'plan_request' AND k.csat_rated_at IS NULL
                    AND NOT EXISTS (SELECT 1 FROM milestone_runs r WHERE r.rule_id = $3 AND r.event_key = 'ticket:' || k.id) ORDER BY k.solved_at LIMIT $4",
            )
            .bind(t).bind(since).bind(rule.id).bind(LIMIT).fetch_all(db).await?;
            rows.into_iter()
                .map(|(id, c, at)| Event {
                    name,
                    key: format!("ticket:{id}"),
                    contact: Some(c),
                    ticket: Some(id),
                    at: Some(at),
                    ..Default::default()
                })
                .collect()
        }
        "setup_finished" => {
            let rows: Vec<(String, Uuid, Option<Uuid>, DateTime<Utc>)> = sqlx::query_as(
                "SELECT x.key, x.contact_id, x.deal, x.at FROM (
                    SELECT 'setup:' || s.id AS key, s.contact_id, NULL::uuid AS deal, s.occurred_at AS at FROM contact_signals s
                     WHERE s.tenant_id = $1 AND s.kind = 'setup_finished' AND s.occurred_at >= $2
                    UNION ALL
                    SELECT 'job:' || o.id, o.contact_id, o.id, o.job_done_at FROM opportunities o
                     WHERE o.tenant_id = $1 AND o.job_done_at >= $2 AND o.contact_id IS NOT NULL) x
                  WHERE NOT EXISTS (SELECT 1 FROM milestone_runs r WHERE r.rule_id = $3 AND r.event_key = x.key) ORDER BY x.at LIMIT $4",
            )
            .bind(t).bind(since).bind(rule.id).bind(LIMIT).fetch_all(db).await?;
            rows.into_iter()
                .map(|(key, c, d, at)| Event {
                    name,
                    key,
                    contact: Some(c),
                    deal: d,
                    at: Some(at),
                    ..Default::default()
                })
                .collect()
        }
        "goal_reached" => {
            let mut out = vec![];
            for g in cfg["goals"].as_array().into_iter().flatten() {
                let (Some(metric), Some(goal)) = (g["metric"].as_str(), g["value"].as_f64()) else {
                    continue;
                };
                let label = g["name"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| format!("{goal} {metric}"));
                // Reached = the first time ever, so someone already past it when the rule was turned on is not greeted.
                let rows: Vec<Who> = sqlx::query_as(
                    "SELECT s.contact_id, min(s.occurred_at) FROM contact_signals s WHERE s.tenant_id = $1 AND s.kind = 'usage' AND lower(s.name) = lower($3) AND s.value >= $4
                      GROUP BY s.contact_id HAVING min(s.occurred_at) >= $2
                       AND NOT EXISTS (SELECT 1 FROM milestone_runs r WHERE r.rule_id = $5 AND r.event_key = 'goal:' || s.contact_id || ':' || $3 || ':' || $4::text) LIMIT $6",
                )
                .bind(t).bind(since).bind(metric).bind(goal).bind(rule.id).bind(LIMIT).fetch_all(db).await?;
                out.extend(rows.into_iter().map(|(c, at)| Event {
                    name,
                    key: format!("goal:{c}:{metric}:{goal}"),
                    contact: Some(c),
                    at: Some(at),
                    context: json!({ "milestone_name": label }),
                    ..Default::default()
                }));
            }
            out
        }
        "joined" => {
            let rows: Vec<Who> = sqlx::query_as(
                "SELECT m.contact_id, min(m.added_at) FROM list_members m WHERE m.tenant_id = $1 GROUP BY m.contact_id HAVING min(m.added_at) >= $2
                    AND NOT EXISTS (SELECT 1 FROM milestone_runs r WHERE r.rule_id = $3 AND r.event_key = 'joined:' || m.contact_id) LIMIT $4",
            )
            .bind(t).bind(since).bind(rule.id).bind(LIMIT).fetch_all(db).await?;
            rows.into_iter()
                .map(|(c, at)| Event {
                    name,
                    key: format!("joined:{c}"),
                    contact: Some(c),
                    at: Some(at),
                    ..Default::default()
                })
                .collect()
        }
        "deal_stalled" => {
            // Each stage may have its own limit: {"stage_limits": {"<stage id>": 14}}.
            let limits = match &cfg["stage_limits"] {
                Value::Object(o) => Value::Object(o.clone()),
                _ => json!({}),
            };
            let rows: Vec<(Uuid, Option<Uuid>, DateTime<Utc>)> = sqlx::query_as(
                "SELECT o.id, o.contact_id, x.last FROM opportunities o
                   CROSS JOIN LATERAL (SELECT GREATEST(o.last_activity_at, o.stage_entered_at) AS last,
                        CASE WHEN $4::jsonb->>(o.stage_id::text) ~ '^[0-9]{1,4}$' THEN ($4::jsonb->>(o.stage_id::text))::int ELSE $3 END AS days) x
                  WHERE o.tenant_id = $1 AND NOT o.is_won AND NOT o.is_lost AND x.days > 0
                    AND x.last + make_interval(days => x.days) BETWEEN $2 AND now()
                    AND NOT EXISTS (SELECT 1 FROM tasks k WHERE k.tenant_id = $1 AND k.opportunity_id = o.id AND k.status = 'open' AND k.source <> 'automation' AND k.due_date >= current_date)
                    AND NOT EXISTS (SELECT 1 FROM milestone_runs r WHERE r.rule_id = $5 AND r.event_key = 'stalled:' || o.id || ':' || floor(extract(epoch FROM x.last))::bigint)
                  ORDER BY x.last LIMIT $6",
            )
            .bind(t).bind(since).bind(num("default_stage_limit_days", 7)).bind(limits).bind(rule.id).bind(LIMIT).fetch_all(db).await?;
            rows.into_iter()
                .map(|(d, c, last)| Event {
                    name,
                    key: format!("stalled:{d}:{}", last.timestamp()),
                    contact: c,
                    deal: Some(d),
                    ..Default::default()
                })
                .collect()
        }
        "reorder_due" => {
            let lead = num("lead_days", 7);
            // The customer's own rhythm (3 or more orders), else what they asked for, else what the product says.
            let rows: Vec<(Uuid, String, DateTime<Utc>, DateTime<Utc>, Option<String>)> = sqlx::query_as(
                "WITH orders AS (
                    SELECT contact_id, name AS product, occurred_at AS at, CASE WHEN data->>'interval_days' ~ '^[0-9]{1,4}$' THEN (data->>'interval_days')::int END AS every, data->>'reorder_link' AS link
                      FROM contact_signals WHERE tenant_id = $1 AND kind = 'order' AND name <> ''
                    UNION ALL
                    SELECT contact_id, product_name, COALESCE(paid_at, created_at), NULL, NULL FROM purchases
                     WHERE tenant_id = $1 AND lower(status) = 'paid' AND interval = 'one_off' AND subscription_id IS NULL),
                 each AS (
                    SELECT contact_id, product, max(at) AS last, count(DISTINCT at::date) AS n, min(at) AS first,
                           (array_agg(every ORDER BY at DESC) FILTER (WHERE every IS NOT NULL))[1] AS every, (array_agg(link ORDER BY at DESC) FILTER (WHERE link IS NOT NULL))[1] AS link
                      FROM orders GROUP BY contact_id, product),
                 due AS (
                    SELECT e.*, e.last + make_interval(days => COALESCE(p.reorder_every_days,
                            CASE WHEN e.n >= $4 THEN GREATEST(1, round(extract(epoch FROM e.last - e.first) / 86400 / (e.n - 1)))::int END, e.every)) AS due
                      FROM each e LEFT JOIN contact_message_preferences p ON p.tenant_id = $1 AND p.contact_id = e.contact_id)
                 SELECT contact_id, product, last, due, link FROM due
                  WHERE due IS NOT NULL AND due - make_interval(days => $3) BETWEEN $2 AND now() AND due > now() - interval '1 day'
                    AND NOT EXISTS (SELECT 1 FROM milestone_runs r WHERE r.rule_id = $5 AND r.event_key = 'reorder:' || contact_id || ':' || product || ':' || last::date) LIMIT $6",
            )
            .bind(t).bind(since).bind(lead).bind(num("min_orders_for_average", 3).max(2) as i64).bind(rule.id).bind(LIMIT).fetch_all(db).await?;
            rows.into_iter().map(|(c, p, last, due, link)| Event {
                name, key: format!("reorder:{c}:{p}:{}", last.date_naive()), contact: Some(c), at: Some(due), by_clock: true,
                context: json!({ "product": p, "last_order": last.format("%B %-d, %Y").to_string(), "reorder_link": link }), ..Default::default() }).collect()
        }
        "contract_ending" => {
            let rows: Vec<(Uuid, String, String, Option<String>)> = sqlx::query_as(
                "SELECT * FROM (SELECT DISTINCT ON (contact_id, name) contact_id, name, data->>'end_date' AS ends, data->>'renewal_link' AS link
                    FROM contact_signals WHERE tenant_id = $1 AND kind = 'contract' AND data->>'end_date' ~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}$' ORDER BY contact_id, name, data->>'end_date' DESC) s
                  WHERE ends > to_char(now(), 'YYYY-MM-DD') AND ends <= to_char(now() + interval '60 days', 'YYYY-MM-DD')
                    AND NOT EXISTS (SELECT 1 FROM contact_signals x WHERE x.tenant_id = $1 AND x.contact_id = s.contact_id AND x.kind = 'cancelled' AND x.occurred_at > now() - interval '60 days')
                    AND NOT EXISTS (SELECT 1 FROM milestone_runs r WHERE r.rule_id = $2 AND r.event_key = 'contract:' || s.contact_id || ':' || s.name || ':' || s.ends) LIMIT $3",
            )
            .bind(t).bind(rule.id).bind(LIMIT).fetch_all(db).await?;
            rows.into_iter().filter_map(|(c, n, ends, link)| {
                let d: NaiveDate = ends.parse().ok()?;
                Some(Event { name, key: format!("contract:{c}:{n}:{ends}"), contact: Some(c), at: Some(d.and_hms_opt(14, 0, 0)?.and_utc()), by_clock: true,
                    context: json!({ "name": n, "end_date": ends, "end_text": d.format("%B %-d, %Y").to_string(), "renewal_link": link }), ..Default::default() })
            }).collect()
        }
        "usage_drop" => {
            let (drop, days) = (num("drop_percent", 30), num("compare_days", 30));
            let rows: Vec<(Uuid, String, f64, f64)> = sqlx::query_as(
                "SELECT s.contact_id, s.name, avg(s.value) FILTER (WHERE s.occurred_at <= now() - make_interval(days => $3)),
                        avg(s.value) FILTER (WHERE s.occurred_at > now() - make_interval(days => $3))
                   FROM contact_signals s JOIN contacts c ON c.id = s.contact_id AND c.created_at < now() - interval '60 days'
                  WHERE s.tenant_id = $1 AND s.kind = 'usage' AND s.value IS NOT NULL AND s.occurred_at > now() - make_interval(days => 2 * $3)
                  GROUP BY s.contact_id, s.name
                 HAVING count(*) FILTER (WHERE s.occurred_at <= now() - make_interval(days => $3)) >= 3
                    AND count(*) FILTER (WHERE s.occurred_at > now() - make_interval(days => $3) AND s.occurred_at >= $2) >= 3
                    AND avg(s.value) FILTER (WHERE s.occurred_at <= now() - make_interval(days => $3)) >= 3
                    AND avg(s.value) FILTER (WHERE s.occurred_at > now() - make_interval(days => $3))
                        <= avg(s.value) FILTER (WHERE s.occurred_at <= now() - make_interval(days => $3)) * (1 - $4 / 100.0) LIMIT $5",
            )
            .bind(t).bind(since).bind(days).bind(drop).bind(LIMIT).fetch_all(db).await?;
            rows.into_iter().map(|(c, n, before, after)| Event {
                name, key: format!("usage:{c}:{n}:{}", Utc::now().format("%Y-%m")), contact: Some(c), by_clock: true,
                context: json!({ "name": n, "before": before, "after": after, "change": format!("{} went from {before:.0} to {after:.0} on average", if n.is_empty() { "usage" } else { &n }) }), ..Default::default() }).collect()
        }
        "quiet" => quiet(db, rule, since, name, num("quiet_days", 60), false).await?,
        "quiet_180" => quiet(db, rule, since, name, 180, true).await?,
        "one_year" => {
            let rows: Vec<Who> = sqlx::query_as(
                "SELECT x.contact_id, min(x.at) + interval '1 year' FROM (
                    SELECT contact_id, COALESCE(paid_at, created_at) AS at FROM purchases WHERE tenant_id = $1 AND lower(status) = 'paid'
                    UNION ALL SELECT contact_id, occurred_at FROM contact_signals WHERE tenant_id = $1 AND kind = 'order') x
                  GROUP BY x.contact_id HAVING min(x.at) + interval '1 year' BETWEEN $2 AND now()
                    AND NOT EXISTS (SELECT 1 FROM contact_signals s WHERE s.tenant_id = $1 AND s.contact_id = x.contact_id AND s.kind = 'cancelled')
                    AND NOT EXISTS (SELECT 1 FROM invoices i WHERE i.tenant_id = $1 AND i.contact_id = x.contact_id AND i.status IN ('sent', 'viewed', 'partly_paid', 'overdue') AND i.due_date < current_date)
                    AND NOT EXISTS (SELECT 1 FROM milestone_runs r WHERE r.rule_id = $3 AND r.event_key = 'year:' || x.contact_id) LIMIT $4",
            )
            .bind(t).bind(since).bind(rule.id).bind(LIMIT).fetch_all(db).await?;
            rows.into_iter()
                .map(|(c, _)| Event {
                    name,
                    key: format!("year:{c}"),
                    contact: Some(c),
                    by_clock: true,
                    ..Default::default()
                })
                .collect()
        }
        _ => vec![],
    })
}

/// "Quiet" is the win-back definition (no reply, click, booking, call or purchase; opens never count)
/// plus sign-ins and orders another app reported. Only people who were active once can go quiet; for the
/// "still want these emails?" question, joining a list counts as the start.
async fn quiet(
    db: &PgPool,
    rule: &AutomationRule,
    since: DateTime<Utc>,
    name: &'static str,
    days: i32,
    list: bool,
) -> Result<Vec<Event>, sqlx::Error> {
    let rows: Vec<Who> = sqlx::query_as(concat!(
        "SELECT id, last FROM (SELECT c.id, GREATEST(",
        winback_signal!(),
        ", (SELECT max(s.occurred_at) FROM contact_signals s WHERE s.tenant_id = c.tenant_id AND s.contact_id = c.id AND s.kind IN ('login', 'order')),
            (SELECT p.kept_at FROM contact_message_preferences p WHERE p.tenant_id = c.tenant_id AND p.contact_id = c.id),
            CASE WHEN $4 THEN (SELECT max(m.added_at) FROM list_members m WHERE m.tenant_id = c.tenant_id AND m.contact_id = c.id) END) AS last
           FROM contacts c WHERE c.tenant_id = $1 AND COALESCE(c.is_active, true) AND NULLIF(btrim(COALESCE(c.email, '')), '') IS NOT NULL
            AND NOT EXISTS (SELECT 1 FROM tickets k WHERE k.tenant_id = $1 AND k.contact_id = c.id AND k.status IN ('new', 'open', 'pending', 'on_hold'))
            AND NOT EXISTS (SELECT 1 FROM opportunities o WHERE o.tenant_id = $1 AND o.contact_id = c.id AND NOT o.is_won AND NOT o.is_lost)
            AND NOT EXISTS (SELECT 1 FROM contact_message_preferences p WHERE p.tenant_id = $1 AND p.contact_id = c.id AND NOT p.marketing_email)) q
          WHERE last + make_interval(days => $3) BETWEEN $2 AND now()
            AND NOT EXISTS (SELECT 1 FROM milestone_runs r WHERE r.rule_id = $5 AND r.contact_id = q.id AND r.event = $6 AND r.started_at > q.last) LIMIT $7"
    ))
    .bind(rule.tenant_id).bind(since).bind(days).bind(list).bind(rule.id).bind(name).bind(LIMIT)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(c, last)| Event {
            name,
            key: format!("{name}:{c}:{}", (last + Duration::seconds(0)).timestamp()),
            contact: Some(c),
            by_clock: true,
            context: json!({ "last_active": last.format("%B").to_string() }),
            ..Default::default()
        })
        .collect())
}
