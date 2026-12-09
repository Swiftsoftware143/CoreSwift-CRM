//! "Is this account actually working?" — one honest answer, computed from real rows.
//!
//! WHY THIS EXISTS
//! ---------------
//! A brand-new account opens a product full of EMPTY TABLES. Nothing says which one to fill first,
//! and the things that silently do nothing until they are set up — a sending domain, a booking
//! calendar with a real resource, a tag an automation can fire on — look identical to a broken
//! product. The rule for this fleet is that a workspace with nothing set up must be TOLD what to
//! add, not shown an empty grid and left to guess.
//!
//! This endpoint answers the question by looking at the data, never at a stored "onboarding done"
//! flag: a flag says what somebody clicked, these say what is true. Each step carries the console tab
//! that fixes it, so the panel is a to-do list with doors rather than advice.
//!
//! Adding a step = one query here and one label in the console. Nothing else reads this shape, so it
//! cannot drift from a screen that does not exist yet.

use axum::{extract::State, Json};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::AppError;
use crate::AppState;

/// One setup step: what it is, whether the DATA says it is done, and where to go to do it.
struct Step {
    key: &'static str,
    title: &'static str,
    why: &'static str,
    tab: &'static str,
    done: bool,
    /// What was actually found, in the customer's language — never "true"/"false".
    detail: String,
}

impl Step {
    fn json(&self) -> Value {
        json!({
            "key": self.key,
            "title": self.title,
            "why": self.why,
            "tab": self.tab,
            "done": self.done,
            "detail": self.detail,
        })
    }
}

/// Counts and booleans, in one round trip each, all scoped to the caller's account.
async fn scalar_i64(db: &PgPool, sql: &str, tid: Uuid) -> i64 {
    sqlx::query_scalar::<_, i64>(sql)
        .bind(tid)
        .fetch_one(db)
        .await
        .unwrap_or(0)
}

/// The dashboard's "Invite a teammate" line, decided by the PLAN as well as the row count.
///
/// A one-seat plan (free = 1 person) makes the step IMPOSSIBLE, and the old copy asked for it anyway:
/// a customer was told "Just you so far." with an Open button that led to a Team screen whose invite
/// answers 402. The honest line names the allowance and the plan that lifts it, and the step's door
/// points at the plan screen instead of a form that cannot succeed (measured on a fresh free
/// workspace, 2026-12-04).
///
/// `people` is the active-people count, `ceiling` the plan's `limit_max_users` (`None` = no ceiling),
/// `unlock` the sentence naming the cheapest ACTIVE plan with more seats (read from the same registry
/// rows the refusal reads, so the two can never disagree).
fn team_step_detail(people: i64, ceiling: Option<i64>, unlock: Option<&str>) -> String {
    if people > 1 {
        return format!("{people} active people.");
    }
    match ceiling {
        Some(0) => match unlock {
            Some(u) => format!("Team seats are not part of your current plan. {u}"),
            None => "Team seats are not part of your current plan.".to_string(),
        },
        Some(l) if l <= 1 => {
            let noun = if l == 1 { "person" } else { "people" };
            match unlock {
                Some(u) => format!(
                    "Your plan includes {l} {noun}, so there is no second seat to invite. {u}"
                ),
                None => {
                    format!("Your plan includes {l} {noun}, so there is no second seat to invite.")
                }
            }
        }
        _ => "Just you so far.".to_string(),
    }
}

/// Where the teammate step's Open button goes: the Team screen when the plan has room for someone,
/// the Billing screen when it does not (a door that can succeed).
fn team_step_tab(people: i64, ceiling: Option<i64>) -> &'static str {
    match ceiling {
        Some(l) if people <= 1 && l <= 1 => "billing",
        _ => "team",
    }
}

pub async fn account_setup(
    State(state): State<AppState>,
    axum::Extension(c): axum::Extension<Claims>,
) -> Result<Json<Value>, AppError> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let db = &state.db;

    // 0. THE ADDRESS (David, 2026-12-09: step 1b at onboarding, REQUIRED before anything is built).
    //    Every other public surface hangs off it, so it is the first line of the list. Reading the
    //    row also mints it for a brand-new account (the placeholder the owner is asked to replace).
    let host = crate::calendar_host::ensure_for_tenant(db, tid).await?;
    let address_confirmed = host
        .as_ref()
        .map(|h| h.confirmed_at.is_some())
        .unwrap_or(false);
    let address_detail = match host.as_ref() {
        Some(h) if h.confirmed_at.is_some() => format!(
            "Your calendar answers at {}.{}.",
            h.subdomain,
            state.config.calendar_system_domain
        ),
        Some(h) => format!(
            "Not chosen yet — the placeholder is {}.{}. Pick the name your customers will see and remember.",
            h.subdomain, state.config.calendar_system_domain
        ),
        None => "No address yet — choose the name your customers will see.".to_string(),
    };

    // 1. A verified sending domain. Without one the account has no identity to send from, so every
    //    automation, campaign and receipt has to borrow the platform's.
    let verified_domains = scalar_i64(
        db,
        "SELECT count(*) FROM private_email_domains WHERE tenant_id = $1 AND verified = true",
        tid,
    )
    .await;
    let any_domain = scalar_i64(
        db,
        "SELECT count(*) FROM private_email_domains WHERE tenant_id = $1",
        tid,
    )
    .await;

    // 2. A mailbox to receive on. A domain with no box is a domain that collects nothing.
    let boxes = scalar_i64(
        db,
        "SELECT count(*) FROM private_email_boxes WHERE tenant_id = $1",
        tid,
    )
    .await;

    // 3. A booking calendar that can actually offer times: the calendar alone offers none until it
    //    has a resource, which is the trap measured on a real account.
    let calendars = scalar_i64(
        db,
        "SELECT count(*) FROM booking_calendars WHERE tenant_id = $1 AND is_active = true",
        tid,
    )
    .await;
    let bookable = scalar_i64(
        db,
        "SELECT count(*) FROM booking_resources r \
           JOIN booking_calendars c ON c.id = r.calendar_id \
          WHERE c.tenant_id = $1 AND c.is_active = true AND r.active = true",
        tid,
    )
    .await;

    // 4. A tag — the thing automations fire on. Every rule in this product is triggered by one.
    let tags = scalar_i64(
        db,
        "SELECT count(*) FROM tags WHERE tenant_id = $1 AND is_active = true",
        tid,
    )
    .await;

    // 5. A live automation rule.
    let rules = scalar_i64(
        db,
        "SELECT count(*) FROM automation_rules WHERE tenant_id = $1 AND is_active = true",
        tid,
    )
    .await;

    // 6. A pipeline with stages — deals need somewhere to sit.
    let staged_pipelines = scalar_i64(
        db,
        "SELECT count(DISTINCT p.id) FROM pipelines p \
           JOIN pipeline_stages s ON s.pipeline_id = p.id \
          WHERE p.tenant_id = $1",
        tid,
    )
    .await;

    // 7. At least one contact, so nothing else is being configured in a vacuum.
    let contacts = scalar_i64(
        db,
        "SELECT count(*) FROM contacts WHERE tenant_id = $1",
        tid,
    )
    .await;

    // 8. An active API key. Every account mints one at signup, so a missing key here means somebody
    //    revoked it — and an AI agent then cannot reach the account at all.
    let keys = scalar_i64(
        db,
        "SELECT count(*) FROM personal_api_keys WHERE tenant_id = $1 AND is_active = true",
        tid,
    )
    .await;

    // 9. A teammate, which is what makes assignment mean anything. Whether that is POSSIBLE is the
    //    plan's answer, not the row count's: a one-seat plan cannot invite anyone, and the step must
    //    say so and open a screen that can actually change it.
    let people = scalar_i64(
        db,
        "SELECT count(*) FROM users WHERE tenant_id = $1 AND is_active = true",
        tid,
    )
    .await;
    let seat_ceiling = crate::features::usage_ceiling(db, tid, crate::auth::team::SEAT_KEY)
        .await
        .ok()
        .flatten();
    let seat_unlock = crate::auth::team::next_seat_sentence(db, 1).await;
    let team_detail = team_step_detail(people, seat_ceiling, seat_unlock.as_deref());
    let team_tab = team_step_tab(people, seat_ceiling);

    // 10. The business profile — the identity every signature, email and broadcast carries. The
    //     record's own rule is that name, street address, phone and website are the details a
    //     business cannot trade or be verified without (`business_profile::missing_required`), yet
    //     this list never asked for them: measured 2026-12-08, all eight live workspaces had an
    //     EMPTY profile, so every message they sent carried no address at all. The step reads the
    //     same record the Business Profile screen writes, so it cannot drift from it.
    let profile = crate::business_profile::load(db, tid).await;
    let profile_missing = profile.missing_required();
    let profile_detail = if profile_missing.is_empty() {
        "Name, address, phone and website are on file.".to_string()
    } else {
        let head: Vec<&str> = profile_missing.iter().take(4).copied().collect();
        let rest = profile_missing.len().saturating_sub(head.len());
        if rest > 0 {
            format!("Still to fill in: {} and {} more.", head.join(", "), rest)
        } else {
            format!("Still to fill in: {}.", head.join(", "))
        }
    };

    let steps = vec![
        Step {
            key: "address",
            title: "Choose your public address",
            why: "Your calendar, campaigns and pages all hang off this name. Pick it before you build, \
                  so the first link you hand out is the one you want to keep.",
            tab: "booking",
            done: address_confirmed,
            detail: address_detail,
        },
        Step {
            key: "business_profile",
            title: "Fill in your business profile",
            why: "Every signature, email and broadcast carries these details, and a commercial \
                  message with no physical address is what mail providers treat as spam.",
            tab: "business-profile",
            done: profile_missing.is_empty(),
            detail: profile_detail,
        },
        Step {
            key: "sending_domain",
            title: "Add and verify a sending domain",
            why: "Until a domain is verified, everything this account sends has to borrow the platform's \
                  address, and the platform's reputation.",
            tab: "email-settings",
            done: verified_domains > 0,
            detail: if verified_domains > 0 {
                format!("{verified_domains} domain(s) verified.")
            } else if any_domain > 0 {
                "A domain is added but not verified yet — add the DNS records it lists.".to_string()
            } else {
                "No domain yet.".to_string()
            },
        },
        Step {
            key: "inbox_address",
            title: "Create a mailbox to receive on",
            why: "A domain with no mailbox collects nothing, and a reply has no address to come from.",
            tab: "inbox",
            done: boxes > 0,
            detail: if boxes > 0 {
                format!("{boxes} mailbox(es) ready.")
            } else {
                "No mailbox yet.".to_string()
            },
        },
        Step {
            key: "booking",
            title: "Make a calendar that can be booked",
            why: "A calendar offers no times until it has a resource, so a shared booking link would \
                  show an empty page.",
            tab: "booking",
            done: bookable > 0,
            detail: if bookable > 0 {
                format!("{bookable} bookable resource(s) across {calendars} calendar(s).")
            } else if calendars > 0 {
                "A calendar exists but has nothing to book — add a resource.".to_string()
            } else {
                "No calendar yet.".to_string()
            },
        },
        Step {
            key: "tags",
            title: "Create your first tag",
            why: "Tags are what automations fire on. Without one, a rule has nothing to start it.",
            tab: "tags",
            done: tags > 0,
            detail: if tags > 0 {
                format!("{tags} tag(s).")
            } else {
                "No tags yet.".to_string()
            },
        },
        Step {
            key: "automation",
            title: "Switch on an automation rule",
            why: "This is the part that does the work while nobody is watching — a welcome mail, a \
                  follow-up, a nudge when a deal goes quiet.",
            tab: "rules",
            done: rules > 0,
            detail: if rules > 0 {
                format!("{rules} live rule(s).")
            } else {
                "No live rules yet.".to_string()
            },
        },
        Step {
            key: "pipeline",
            title: "Set up a pipeline with stages",
            why: "Deals need somewhere to sit, and a board with no stages has nowhere to drag them.",
            tab: "pipelines",
            done: staged_pipelines > 0,
            detail: if staged_pipelines > 0 {
                format!("{staged_pipelines} pipeline(s) with stages.")
            } else {
                "No staged pipeline yet.".to_string()
            },
        },
        Step {
            key: "contacts",
            title: "Add your first contact",
            why: "Everything else in the product describes people — deals, tags, bookings and \
                  conversations all hang off a contact.",
            tab: "contacts",
            done: contacts > 0,
            detail: if contacts > 0 {
                format!("{contacts} contact(s).")
            } else {
                "No contacts yet.".to_string()
            },
        },
        Step {
            key: "api_key",
            title: "Keep an API key active",
            why: "The key is how an AI agent or your own scripts reach this account. Every account is \
                  issued one at signup.",
            tab: "mcp",
            done: keys > 0,
            detail: if keys > 0 {
                format!("{keys} active key(s).")
            } else {
                "No active key — mint one on the MCP screen.".to_string()
            },
        },
        Step {
            key: "team",
            title: "Invite a teammate",
            why: "One person cannot answer every conversation. Assignment only means something once \
                  there is somebody to assign to.",
            tab: team_tab,
            done: people > 1,
            detail: team_detail,
        },
    ];

    let done = steps.iter().filter(|s| s.done).count();
    let total = steps.len();
    // The NEXT thing to do, named. A panel that lists nine items and does not say which one first is
    // a wall, not a guide.
    let next = steps
        .iter()
        .find(|s| !s.done)
        .map(|s| json!({ "key": s.key, "title": s.title, "tab": s.tab }));

    Ok(Json(json!({
        "account_id": tid,
        "done": done,
        "total": total,
        "all_done": done == total,
        "next": next,
        "steps": steps.iter().map(|s| s.json()).collect::<Vec<_>>(),
    })))
}

#[cfg(test)]
mod tests {
    use super::{team_step_detail, team_step_tab};

    const UNLOCK: Option<&str> = Some("Starter includes 3 people for $29/month.");

    #[test]
    fn a_one_seat_plan_does_not_ask_for_an_impossible_invite() {
        let d = team_step_detail(1, Some(1), UNLOCK);
        assert!(d.contains("includes 1 person"), "{d}");
        assert!(d.contains("Starter includes 3 people"), "{d}");
        assert!(!d.contains("Just you so far"), "{d}");
        assert_eq!(team_step_tab(1, Some(1)), "billing");
    }

    #[test]
    fn a_plan_with_seats_keeps_the_real_invite_door() {
        assert_eq!(team_step_detail(1, Some(15), UNLOCK), "Just you so far.");
        assert_eq!(team_step_tab(1, Some(15)), "team");
        // a tenant with no plan row carries no ceiling (module_registry `no_plan` arm)
        assert_eq!(team_step_detail(1, None, None), "Just you so far.");
        assert_eq!(team_step_tab(1, None), "team");
    }

    #[test]
    fn a_plan_without_the_seat_feature_says_so() {
        let d = team_step_detail(1, Some(0), UNLOCK);
        assert!(
            d.starts_with("Team seats are not part of your current plan."),
            "{d}"
        );
        assert_eq!(team_step_tab(1, Some(0)), "billing");
    }

    #[test]
    fn an_account_that_already_has_a_teammate_is_done_whatever_the_plan() {
        assert_eq!(team_step_detail(3, Some(1), UNLOCK), "3 active people.");
        assert_eq!(team_step_tab(3, Some(1)), "team");
    }
}
