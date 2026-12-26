//! Plan/capacity and the AMBER rule for the template library (kanban t_cf475ea4, spec E).
//!
//! Two refusals live here so every door answers the same sentence:
//!
//! * **Plan rank** — a template has a minimum tier. A lower tier is refused with a sentence that
//!   NAMES the pack and the plan ("Professional pack … your workspace is on Starter").
//! * **Capacity** — sequence count is an entitlement (David, 2026-12-08). The limit is a row in
//!   `plan_capacity`; paused and archived rows do not count, and the refusal says "X of Y used".
//! * **AMBER** — a `[AMBER: …]` marker is a field the operator has not written yet. ACTIVATION is
//!   refused and the sentence names each marker and the step it sits in. Tokens are a different
//!   thing: `merge_tokens` replaces an unknown `{{…}}` with its catalogue fallback, so a known field
//!   always renders and a typo is reported before the mail leaves.

use crate::errors::AppError;
use sqlx::PgPool;
use uuid::Uuid;

/// Rank of a plan slug. Unknown slugs sort as the free tier: a plan this build does not know must
/// never widen access.
pub fn rank_of_plan(slug: &str) -> i32 {
    match slug {
        "starter" => 1,
        "pro" | "professional" => 2,
        "enterprise" | "agency" => 3,
        _ => 0,
    }
}

/// The name a person sees for a rank (the sentence names a pack, never a number).
pub fn plan_label(rank: i32) -> &'static str {
    match rank {
        1 => "Starter",
        2 => "Professional",
        3 => "Enterprise",
        _ => "Free",
    }
}

/// The name of the plan a workspace is actually ON, for a sentence a person reads ("your workspace
/// is on Agency"). `plan_label` names a RANK — the packs a template belongs to — and Agency shares
/// rank 3 with Enterprise, so a rank label in "Your plan" told six paying Agency workspaces they
/// were on "Enterprise" (measured live 2026-12-09 on the Templates screen). Unknown slugs fall back
/// to their rank's name, so a plan added to the table without a code change still reads as a tier.
pub fn plan_name(slug: &str) -> &'static str {
    match slug {
        "free" => "Free",
        "inbox" => "Inbox",
        "starter" => "Starter",
        "pro" => "Pro",
        "professional" => "Professional",
        "enterprise" => "Enterprise",
        "agency" => "Agency",
        other => plan_label(rank_of_plan(other)),
    }
}

/// `(max_sequences, max_playbooks)` for a plan. A slug with no row gets ZERO, not unlimited: the
/// refusal is a sentence, and an accidental `0` is a bug an operator can see.
pub fn capacity_of_plan(slug: &str) -> (i32, i32) {
    match slug {
        "free" => (8, 2),
        "starter" => (20, 5),
        "pro" | "professional" => (35, 10),
        "enterprise" | "agency" => (100, 25),
        _ => (0, 0),
    }
}

/// The tenant's current plan slug. Falls back to `free` when no row exists — the narrowest tier.
pub async fn tenant_plan_slug(db: &PgPool, tenant_id: Uuid) -> String {
    sqlx::query_scalar::<_, String>(
        "SELECT p.slug
           FROM tenant_plans tp
           JOIN plans p ON p.id = tp.plan_id
          WHERE tp.tenant_id = $1 AND tp.status IN ('active', 'trialing')
          LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .unwrap_or_else(|| "free".to_string())
}

/// Sequences that COUNT against the entitlement: everything except paused and archived.
pub async fn used_sequences(db: &PgPool, tenant_id: Uuid) -> i64 {
    sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM email_campaigns
          WHERE tenant_id = $1 AND status NOT IN ('paused', 'archived')",
    )
    .bind(tenant_id)
    .fetch_one(db)
    .await
    .unwrap_or(0)
}

/// The capacity sentence. `used` and `limit` are the real numbers the console shows ("X of Y used").
pub fn capacity_refusal(used: i64, limit: i32) -> AppError {
    AppError::UpgradeRequired(format!(
        "Your plan includes {limit} sequences and {used} are already in use (paused and archived \
         ones do not count). Archive one, or upgrade your plan, to install this template."
    ))
}

/// Check capacity before a creation door writes. Returns the numbers so the caller can echo them.
pub async fn ensure_sequence_capacity(
    db: &PgPool,
    tenant_id: Uuid,
) -> Result<(i64, i32), AppError> {
    let plan = tenant_plan_slug(db, tenant_id).await;
    let (limit, _) = capacity_of_plan(&plan);
    let used = used_sequences(db, tenant_id).await;
    if used >= limit as i64 {
        return Err(capacity_refusal(used, limit));
    }
    Ok((used, limit))
}

/// Refuse an install from a template this plan does not include, naming the pack and the plan.
pub fn plan_refusal(min_rank: i32, plan_slug: &str) -> AppError {
    let want = plan_label(min_rank);
    let have = plan_name(plan_slug);
    AppError::UpgradeRequired(format!(
        "This template is part of the {want} pack, and your workspace is on {have}. Upgrade to \
         {want} to install it."
    ))
}

/// Every `[AMBER …]` marker in one piece of text, in order, without duplicates.
pub fn amber_markers(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("[AMBER") {
        let tail = &rest[start..];
        let end = tail.find(']').map(|i| i + 1).unwrap_or(tail.len());
        let marker = tail[..end].to_string();
        if !out.contains(&marker) {
            out.push(marker);
        }
        rest = &tail[end..];
    }
    out
}

/// Every `{{token}}` in one step text whose name this build cannot fill, in order, without
/// duplicates. `is_known` covers the catalogue's dotted prefixes and the legacy bare names, so a
/// seeded, installed or hand-edited step that names `{{booking_link}}` reads as a gap before it
/// can be activated rather than an empty link at send time.
pub fn unknown_tokens(text: &str) -> Vec<String> {
    crate::merge_tokens::tokens_in(text)
        .into_iter()
        .filter(|t| !crate::merge_tokens::is_known(t))
        .collect()
}

/// Refuse activation when any step names a merge field this build cannot fill, naming each field
/// and the step it sits in (the same shape as [`ensure_no_amber`]). Reads the STORED steps, so a
/// template edited after install cannot slip past. Nothing is sent and nothing is activated.
pub async fn ensure_no_unknown_tokens(
    db: &PgPool,
    tenant_id: Uuid,
    campaign_id: Uuid,
) -> Result<(), AppError> {
    let rows: Vec<(i32, Option<String>, String)> = sqlx::query_as(
        "SELECT s.step_order, s.subject, s.body
           FROM email_campaign_steps s
           JOIN email_campaigns c ON c.id = s.campaign_id
          WHERE s.campaign_id = $1 AND c.tenant_id = $2
          ORDER BY s.step_order",
    )
    .bind(campaign_id)
    .bind(tenant_id)
    .fetch_all(db)
    .await?;

    let mut named: Vec<String> = Vec::new();
    for (order, subject, body) in rows {
        for token in unknown_tokens(subject.as_deref().unwrap_or("")) {
            named.push(format!("step {order} subject uses {{{{ {token} }}}}"));
        }
        for token in unknown_tokens(&body) {
            named.push(format!("step {order} body uses {{{{ {token} }}}}"));
        }
    }
    if named.is_empty() {
        return Ok(());
    }
    Err(AppError::Validation(format!(
        "This sequence cannot be activated: {} merge field{} cannot be filled — {}. Edit the \
         step{} and activate again (the field list is under Merge fields).",
        named.len(),
        if named.len() == 1 { "" } else { "s" },
        named.join("; "),
        if named.len() == 1 { "" } else { "s" },
    )))
}

/// Refuse activation when any step still carries an unresolved AMBER field, naming each field and
/// the step it sits in. Reads the steps the database holds, not the request body.
pub async fn ensure_no_amber(
    db: &PgPool,
    tenant_id: Uuid,
    campaign_id: Uuid,
) -> Result<(), AppError> {
    let rows: Vec<(i32, Option<String>, String)> = sqlx::query_as(
        "SELECT s.step_order, s.subject, s.body
           FROM email_campaign_steps s
           JOIN email_campaigns c ON c.id = s.campaign_id
          WHERE s.campaign_id = $1 AND c.tenant_id = $2
          ORDER BY s.step_order",
    )
    .bind(campaign_id)
    .bind(tenant_id)
    .fetch_all(db)
    .await?;

    let mut named: Vec<String> = Vec::new();
    for (order, subject, body) in rows {
        for marker in amber_markers(subject.as_deref().unwrap_or("")) {
            named.push(format!("step {order} subject carries {marker}"));
        }
        for marker in amber_markers(&body) {
            named.push(format!("step {order} body carries {marker}"));
        }
    }
    if named.is_empty() {
        return Ok(());
    }
    Err(AppError::Validation(format!(
        "This sequence cannot be activated: {} field{} still need your words — {}. Edit \
         {} and activate again.",
        named.len(),
        if named.len() == 1 { "" } else { "s" },
        named.join("; "),
        if named.len() == 1 { "it" } else { "them" },
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workspace_reads_its_own_plan_name_not_its_rank() {
        assert_eq!(plan_name("agency"), "Agency");
        assert_eq!(plan_name("professional"), "Professional");
        assert_eq!(plan_name("pro"), "Pro");
        assert_eq!(plan_name("enterprise"), "Enterprise");
        assert_eq!(plan_name("free"), "Free");
        // A slug this build has never heard of must still read as a tier, never as a raw slug.
        assert_eq!(plan_name("some-new-plan"), "Free");
    }

    #[test]
    fn an_unknown_merge_field_is_named_and_a_known_one_passes() {
        assert_eq!(
            unknown_tokens("Rebook here: {{booking_link}}"),
            vec!["booking_link".to_string()]
        );
        assert!(unknown_tokens(
            "Hi {{contact.first_name}} — book at {{business.calendar_link}} ({{sender.name}})"
        )
        .is_empty());
        // A token this module promises to fill is known even when the value is empty today.
        assert!(unknown_tokens("{{business.review_link}} {{app.url}}").is_empty());
    }

    #[test]
    fn the_upgrade_sentence_names_the_plan_the_workspace_is_on() {
        let err = plan_refusal(2, "agency");
        let sentence = format!("{err:?}");
        assert!(
            sentence.contains("your workspace is on Agency"),
            "the refusal must name Agency, not the rank label: {sentence}"
        );
        assert!(
            !sentence.contains("on Enterprise"),
            "the refusal must never tell an Agency workspace it is on Enterprise: {sentence}"
        );
    }
}
