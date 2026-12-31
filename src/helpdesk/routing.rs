//! SKILLS-BASED ROUTING (audit gap 2.12): the right person, not just the next one.
//!
//! An account gives its people skills and writes rules ("billing questions need `billing`"). A new
//! ticket is read against the rules in order; the first match decides the skill, and the ticket goes to
//! the person with that skill who has the fewest open tickets. Nobody free, or no rule matched: it waits
//! in the fallback queue, unassigned, where everybody can see it.
//!
//! EVERY DOOR IS COVERED by a pass, not by a call in each door. Tickets arrive from the console, email,
//! the widget, the portal, the API and the Hub; `tickets.routed_at IS NULL` is the work list, so a door
//! added tomorrow is routed too. An account with no rules is left exactly as it was.
//!
//! SLA alerts use the same rules: a ticket that is about to be late and belongs to nobody is routed
//! again first, and the person it lands on is told inside the console.

use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::errors::AppError;

pub const OPEN: &str = "('new', 'open', 'pending', 'on_hold')";

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Rule {
    pub id: Uuid,
    pub name: String,
    pub position: i32,
    pub is_active: bool,
    pub categories: Vec<String>,
    pub languages: Vec<String>,
    pub channels: Vec<String>,
    pub keywords: Vec<String>,
    pub skill: String,
    pub queue_id: Option<Uuid>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Facts {
    pub subject: String,
    pub description: String,
    pub source: String,
    pub category: Option<String>,
    pub language: Option<String>,
}

pub fn clean(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for v in list {
        let v = crate::security::free_text::strip_nul(v)
            .trim()
            .to_lowercase()
            .chars()
            .take(80)
            .collect::<String>();
        if !v.is_empty() && !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

/// Whole words only, so "bill" does not match "billboard" and "pos" does not match "position".
fn has_word(text: &str, word: &str) -> bool {
    let mut from = 0;
    while let Some(i) = text[from..].find(word) {
        let (a, b) = (from + i, from + i + word.len());
        let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
        if edge(text[..a].chars().next_back()) && edge(text[b..].chars().next()) {
            return true;
        }
        from = a + text[a..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// Every condition a rule names must hold; a list inside one condition is "any of these". A rule that
/// names no condition is the account's catch-all.
pub fn matches(rule: &Rule, f: &Facts) -> bool {
    let one_of = |list: &[String], v: Option<&str>| {
        list.is_empty() || v.is_some_and(|v| list.contains(&v.trim().to_lowercase()))
    };
    let text = format!("{} {}", f.subject, f.description).to_lowercase();
    rule.is_active
        && one_of(&rule.categories, f.category.as_deref())
        && one_of(&rule.languages, f.language.as_deref())
        && one_of(&rule.channels, Some(&f.source))
        && (rule.keywords.is_empty() || rule.keywords.iter().any(|k| has_word(&text, k)))
}

pub async fn rules(conn: &mut PgConnection, tenant: Uuid) -> Result<Vec<Rule>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, position, is_active, categories, languages, channels, keywords, skill, queue_id
           FROM helpdesk_routing_rules WHERE tenant_id = $1 ORDER BY position, created_at, id",
    )
    .bind(tenant)
    .fetch_all(conn)
    .await
}

/// The person with this skill who has the fewest open tickets. A tie goes to whoever was given one
/// longest ago. Someone switched off, or at their own limit, is passed over.
async fn least_busy(
    conn: &mut PgConnection,
    tenant: Uuid,
    skill: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT a.user_id
           FROM helpdesk_agents a
           JOIN users u ON u.id = a.user_id AND u.tenant_id = a.tenant_id AND u.is_active AND u.closed_at IS NULL
           LEFT JOIN LATERAL (
                SELECT count(*) AS n FROM tickets t
                 WHERE t.tenant_id = a.tenant_id AND t.assigned_to = a.user_id
                   AND t.status IN ('new', 'open', 'pending', 'on_hold')) load ON true
          WHERE a.tenant_id = $1 AND a.takes_tickets AND $2 = ANY (a.skills)
            AND (a.max_open IS NULL OR load.n < a.max_open)
          ORDER BY load.n, a.last_routed_at NULLS FIRST, a.user_id
          LIMIT 1",
    )
    .bind(tenant)
    .bind(skill)
    .fetch_optional(conn)
    .await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Routed {
    /// (person, rule name)
    Assigned(Uuid, String),
    Queued(String),
    /// Already owned, closed, or this account does not use routing.
    Left,
}

/// Route one ticket. `again` lets the SLA pass try a ticket that is waiting in a queue.
///
/// One account is routed one ticket at a time (an advisory lock), so two tickets arriving together
/// cannot both see the same person as the least busy.
pub async fn route(db: &PgPool, ticket: Uuid, again: bool) -> Result<Routed, AppError> {
    let mut tx = db.begin().await?;
    let tenant: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT tenant_id FROM tickets WHERE id = $1")
            .bind(ticket)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(Some(tenant)) = tenant else {
        return Ok(Routed::Left);
    };
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('ticket-routing:' || $1::text, 0))")
        .bind(tenant)
        .execute(&mut *tx)
        .await?;
    let facts: Option<Facts> = sqlx::query_as(
        "SELECT subject, description, source, category, language FROM tickets
          WHERE id = $1 AND (routed_at IS NULL OR $2) AND assigned_to IS NULL AND merged_into_id IS NULL
            AND source <> 'plan_request' AND status IN ('new', 'open', 'pending', 'on_hold')
            AND NOT EXISTS (SELECT 1 FROM private_email_messages m WHERE m.ticket_id = tickets.id AND m.assigned_user_id IS NOT NULL)
            FOR UPDATE",
    )
    .bind(ticket)
    .bind(again)
    .fetch_optional(&mut *tx)
    .await?;
    let settings: (bool, Option<Uuid>) = sqlx::query_as(
        "SELECT enabled, fallback_queue_id FROM helpdesk_routing_settings WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await?
    .unwrap_or((true, None));
    let rules = rules(&mut tx, tenant).await?;
    let Some(facts) = facts.filter(|_| settings.0 && rules.iter().any(|r| r.is_active)) else {
        sqlx::query("UPDATE tickets SET routed_at = COALESCE(routed_at, now()) WHERE id = $1")
            .bind(ticket)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(Routed::Left);
    };

    let rule = rules.iter().find(|r| matches(r, &facts));
    let person = match rule {
        Some(r) => least_busy(&mut tx, tenant, &r.skill).await?,
        None => None,
    };
    let queue = rule.and_then(|r| r.queue_id).or(settings.1);
    let (routed, note) = match (rule, person) {
        (Some(r), Some(p)) => {
            let who: String = sqlx::query_scalar(
                "SELECT COALESCE(NULLIF(btrim(name), ''), email)::text FROM users WHERE id = $1",
            )
            .bind(p)
            .fetch_one(&mut *tx)
            .await?;
            sqlx::query("UPDATE helpdesk_agents SET last_routed_at = now() WHERE tenant_id = $1 AND user_id = $2")
                .bind(tenant)
                .bind(p)
                .execute(&mut *tx)
                .await?;
            (
                Routed::Assigned(p, r.name.clone()),
                format!("Assigned to {who} by the rule \"{}\".", r.name),
            )
        }
        (Some(r), None) => (
            Routed::Queued(r.name.clone()),
            format!(
                "The rule \"{}\" needs someone with the skill \"{}\", and nobody is free. Waiting in the queue.",
                r.name, r.skill
            ),
        ),
        (None, _) => (
            Routed::Queued(String::new()),
            "No routing rule matched. Waiting in the queue.".to_string(),
        ),
    };
    sqlx::query(
        "UPDATE tickets SET assigned_to = COALESCE($2, assigned_to), queue_id = COALESCE($3, queue_id),
                routed_at = now(), routed_by = $4, updated_at = now() WHERE id = $1",
    )
    .bind(ticket)
    .bind(person)
    .bind(queue)
    .bind(rule.map(|r| r.name.as_str()).unwrap_or("fallback queue"))
    .execute(&mut *tx)
    .await?;
    // A second look that changed nothing is not worth a second line on the timeline.
    if !again || person.is_some() {
        event(&mut tx, ticket, &note).await?;
    }
    tx.commit().await?;
    if let Some(p) = person {
        tell(db, tenant, p, ticket, "A ticket was assigned to you").await;
    }
    Ok(routed)
}

pub async fn event(
    conn: &mut PgConnection,
    ticket: Uuid,
    message: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO ticket_messages (ticket_id, sender_type, kind, message) VALUES ($1, 'system', 'event', $2)")
        .bind(ticket)
        .bind(message)
        .execute(conn)
        .await
        .map(|_| ())
}

/// A bell notice inside the console. Nothing leaves the building.
pub async fn tell(db: &PgPool, tenant: Uuid, user: Uuid, ticket: Uuid, title: &str) {
    let done = sqlx::query(
        "INSERT INTO notifications (id, tenant_id, user_id, title, message, notification_type, metadata)
         SELECT gen_random_uuid(), $1, $2, $3, 'CS-' || COALESCE(t.number::text, '?') || ': ' || t.subject,
                'support_ticket', $5
           FROM tickets t WHERE t.id = $4 AND t.tenant_id = $1",
    )
    .bind(tenant)
    .bind(user)
    .bind(title)
    .bind(ticket)
    .bind(json!({ "ticket_id": ticket }))
    .execute(db)
    .await;
    if let Err(e) = done {
        tracing::warn!(%ticket, error = %e, "a ticket notice was not written");
    }
}

/// The worker's pass: everything that arrived since the last one.
pub async fn run_pending(db: &PgPool) -> usize {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tickets WHERE routed_at IS NULL AND tenant_id IS NOT NULL ORDER BY created_at LIMIT 200",
    )
    .fetch_all(db)
    .await
    .unwrap_or_else(|e| {
        tracing::error!(error = %e, "ticket routing: the work list could not be read");
        vec![]
    });
    let mut n = 0;
    for id in ids {
        match route(db, id, false).await {
            Ok(Routed::Assigned(..)) => n += 1,
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(ticket = %id, error = %e, "ticket routing failed; it will be tried again")
            }
        }
    }
    n
}

/// SLA ALERTS USE THE SAME RULES. Called with the clocks: a ticket whose promise is close or missed,
/// and which nobody owns, is routed again; whoever owns it is told once per clock per stage
/// (`ticket_escalations` is the ledger, audience `agent`).
pub async fn alert_due(db: &PgPool) -> usize {
    let due: Vec<(Uuid, Uuid, Option<Uuid>, String, String)> = sqlx::query_as(
        "SELECT t.id, t.tenant_id, t.assigned_to, c.clock, c.stage FROM tickets t
          CROSS JOIN LATERAL (
             SELECT 'first_response' AS clock, CASE WHEN t.first_response_due < now() THEN 'breached' ELSE 'due_soon' END AS stage
              WHERE t.first_responded_at IS NULL AND t.first_response_due <= now() + interval '60 minutes'
             UNION ALL
             SELECT 'resolution', CASE WHEN t.resolution_due < now() THEN 'breached' ELSE 'due_soon' END
              WHERE t.solved_at IS NULL AND t.resolution_due <= now() + interval '60 minutes') c
          WHERE t.tenant_id IS NOT NULL AND t.merged_into_id IS NULL AND t.source <> 'plan_request'
            AND t.status IN ('new', 'open', 'pending', 'on_hold')
            AND EXISTS (SELECT 1 FROM helpdesk_routing_rules r WHERE r.tenant_id = t.tenant_id AND r.is_active)
            AND NOT EXISTS (SELECT 1 FROM ticket_escalations e WHERE e.ticket_id = t.id AND e.clock = c.clock
                             AND e.rung = c.stage AND e.audience = 'agent')
          ORDER BY LEAST(t.first_response_due, t.resolution_due) LIMIT 200",
    )
    .fetch_all(db)
    .await
    .unwrap_or_else(|e| {
        tracing::error!(error = %e, "SLA alerts: the due list could not be read");
        vec![]
    });
    let mut told = 0;
    for (ticket, tenant, owner, clock, stage) in due {
        let owner = match owner {
            Some(o) => Some(o),
            None => match route(db, ticket, true).await {
                Ok(Routed::Assigned(p, _)) => Some(p),
                _ => None,
            },
        };
        // Nobody to tell yet: no ledger row, so the next pass looks again.
        let Some(owner) = owner else { continue };
        let first: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO ticket_escalations (tenant_id, ticket_id, clock, rung, audience, delivered, detail)
             VALUES ($1, $2, $3, $4, 'agent', true, 'told in the console')
             ON CONFLICT (ticket_id, clock, rung, audience) DO NOTHING RETURNING id",
        )
        .bind(tenant)
        .bind(ticket)
        .bind(&clock)
        .bind(&stage)
        .fetch_optional(db)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(%ticket, error = %e, "SLA alert not recorded");
            None
        });
        if first.is_some() {
            let what = if clock == "first_response" {
                "First reply"
            } else {
                "Resolution"
            };
            let title = if stage == "breached" {
                format!("{what} is late")
            } else {
                format!("{what} is due within the hour")
            };
            tell(db, tenant, owner, ticket, &title).await;
            told += 1;
        }
    }
    told
}

#[derive(Debug, Deserialize)]
pub struct RuleBody {
    pub name: String,
    pub skill: String,
    #[serde(default)]
    pub position: Option<i32>,
    #[serde(default)]
    pub is_active: Option<bool>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub languages: Vec<String>,
    #[serde(default)]
    pub channels: Vec<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub queue_id: Option<Uuid>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(words: &[&str], channels: &[&str]) -> Rule {
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
        Rule {
            id: Uuid::nil(),
            name: "r".into(),
            position: 0,
            is_active: true,
            categories: vec![],
            languages: vec![],
            channels: v(channels),
            keywords: v(words),
            skill: "billing".into(),
            queue_id: None,
        }
    }

    #[test]
    fn a_rule_needs_every_condition_and_matches_whole_words() {
        let f = Facts {
            subject: "My BILL is wrong".into(),
            description: "position 3 of the café menu".into(),
            source: "email".into(),
            category: Some("Billing".into()),
            language: None,
        };
        assert!(matches(&rule(&["bill"], &[]), &f));
        assert!(matches(&rule(&["wrong", "nope"], &["email"]), &f));
        assert!(!matches(&rule(&["bill"], &["widget"]), &f));
        assert!(!matches(&rule(&["pos"], &[]), &f), "part of a word");
        assert!(matches(&rule(&["café"], &[]), &f), "accents");
        assert!(
            matches(&rule(&[], &[]), &f),
            "no condition is the catch-all"
        );
        let mut r = rule(&[], &[]);
        r.categories = vec!["billing".into()];
        assert!(matches(&r, &f));
        r.languages = vec!["es".into()];
        assert!(
            !matches(&r, &f),
            "unknown language does not match a language rule"
        );
        r.is_active = false;
        assert!(!matches(&r, &f));
    }
}
