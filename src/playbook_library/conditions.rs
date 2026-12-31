//! THE MILESTONE CONDITIONS — what a v1 message's `condition` means on the send path.
//!
//! Rules (coreswift-playbooks v1): a message with a condition is sent ONLY while that condition
//! holds. The campaign runner asks [`holds`] before a conditional step leaves. A condition this
//! engine cannot PROVE true from the database is HELD (the enrolment waits, nothing is sent) —
//! never treated as true, because sending a "setup isn't finished" note to someone who finished is
//! worse than holding. Only two can be proven from rows today:
//!
//! * `not_rated`   — the contact's latest closed ticket carries no rating (`csat_score IS NULL`).
//! * `rating_low`  — the contact's latest rated ticket scored 1 or 2.
//!
//! The other twelve (`setup_not_finished`, `not_ordered`, `no_decision`, `not_recovered`,
//! `still_stalled`, `not_contacted`, `not_kept_open`, `not_clicked`, `joined`,
//! `preferences_changed`, `quiet_180`, `quiet_180_no_answer`) name events the app does not record
//! yet; they stay HELD until the engine that records them lands.

use sqlx::PgPool;
use uuid::Uuid;

use super::milestone::CONDITIONS;

/// Is `key` one of the 14 v1 conditions?
pub fn known(key: &str) -> bool {
    CONDITIONS.contains(&key)
}

/// The verdict for one condition on one contact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Proven to hold — the message may go.
    True,
    /// Proven NOT to hold — hold (the condition may clear later; never send while it is false).
    False,
    /// This engine cannot decide it from rows — hold, and say so.
    Unknown,
}

/// Evaluate one condition for a contact. `Unknown` for anything not yet provable.
pub async fn evaluate(
    db: &PgPool,
    tenant: Uuid,
    contact_id: Uuid,
    key: &str,
) -> Result<Verdict, sqlx::Error> {
    match key {
        // Latest closed ticket for the contact, with its rating.
        "rating_low" => {
            let score: Option<Option<i32>> = sqlx::query_scalar(
                "SELECT csat_score FROM tickets \
                  WHERE tenant_id = $1 AND contact_id = $2 AND csat_score IS NOT NULL \
                  ORDER BY COALESCE(solved_at, updated_at) DESC NULLS LAST LIMIT 1",
            )
            .bind(tenant)
            .bind(contact_id)
            .fetch_optional(db)
            .await?;
            Ok(match score {
                Some(Some(s)) if (1..=2).contains(&s) => Verdict::True,
                Some(_) => Verdict::False,
                None => Verdict::Unknown,
            })
        }
        "not_rated" => {
            let rated: Option<Option<i32>> = sqlx::query_scalar(
                "SELECT csat_score FROM tickets \
                  WHERE tenant_id = $1 AND contact_id = $2 \
                    AND lower(COALESCE(status, 'new')) IN ('closed', 'solved', 'resolved') \
                  ORDER BY COALESCE(solved_at, updated_at) DESC NULLS LAST LIMIT 1",
            )
            .bind(tenant)
            .bind(contact_id)
            .fetch_optional(db)
            .await?;
            Ok(match rated {
                Some(None) => Verdict::True,
                Some(Some(_)) => Verdict::False,
                None => Verdict::Unknown,
            })
        }
        _ => Ok(Verdict::Unknown),
    }
}

/// The send-path question: proven true? Everything else holds.
pub async fn holds(db: &PgPool, tenant: Uuid, contact_id: Uuid, key: &str) -> bool {
    matches!(
        evaluate(db, tenant, contact_id, key).await,
        Ok(Verdict::True)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocabulary_matches_the_14_conditions() {
        assert_eq!(CONDITIONS.len(), 14);
        assert!(known("setup_not_finished"));
        assert!(known("quiet_180_no_answer"));
        assert!(!known("made_up"));
    }
}
