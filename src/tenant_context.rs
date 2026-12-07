//! Tenant context — the ONE place the app knows which workspace it is acting for.
//!
//! ARCHITECTURE.md rule 2 (card t_2d83618d, M7). Until this module existed, the tenant lived only in
//! each handler's local variable: `let t = Uuid::parse_str(&c.claims.aid)?`. That is fine while the
//! only thing enforcing isolation is a `WHERE tenant_id = $1` somebody remembered to write, and it
//! stops being fine the moment row-level security reads `app.tenant_id` — a query that runs without
//! the context set must DENY, not fall back to "every tenant".
//!
//! FAIL-CLOSED means three things here:
//!   * the database's default is the EMPTY string, set on every pooled connection (`db::connect`);
//!   * a request that carries no identity gets `None`, never a default tenant;
//!   * [`require`] is the only way to read it and it REFUSES when the context is absent, so a
//!     future RLS-era code path cannot accidentally run unscoped.
//!
//! At M7 this is context only: no policy reads it yet (that is M8-M11). Setting it now means the
//! app learns to carry the context a deploy BEFORE anything enforces it — the ordering the programme
//! chose so that a bad step is one revert away.

use uuid::Uuid;

use crate::errors::AppError;

tokio::task_local! {
    /// The tenant this async task is acting for. `None` = no identity (fail-closed).
    static TENANT_SCOPE: Option<Uuid>;
}

/// Run `future` with the given tenant as its context.
pub async fn scope<F>(tenant: Option<Uuid>, future: F) -> F::Output
where
    F: std::future::Future,
{
    TENANT_SCOPE.scope(tenant, future).await
}

/// The tenant this task is acting for, if any. Never panics and never invents a value.
pub fn current() -> Option<Uuid> {
    TENANT_SCOPE.try_with(|v| *v).unwrap_or(None)
}

/// The tenant, or a refusal.
///
/// This is what a database writer should call once the context can be enforced: "I have no tenant
/// here" must be a 500/400, never a query that runs across every workspace.
pub fn require() -> Result<Uuid, AppError> {
    current().ok_or_else(|| {
        AppError::Internal(
            "no tenant context on this task: refusing to run an unscoped database operation".into(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outside_a_scope_there_is_no_tenant() {
        assert_eq!(current(), None, "default must be fail-closed");
        assert!(require().is_err(), "require must refuse without context");
    }

    #[tokio::test]
    async fn scope_sets_and_restores_the_context() {
        let t = Uuid::new_v4();
        scope(Some(t), async {
            assert_eq!(current(), Some(t));
            assert_eq!(require().ok(), Some(t));
        })
        .await;
        assert_eq!(current(), None, "the scope must not leak past its future");
    }

    #[tokio::test]
    async fn nested_scopes_see_their_own_tenant() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        scope(Some(a), async {
            assert_eq!(current(), Some(a));
            scope(Some(b), async {
                assert_eq!(current(), Some(b));
            })
            .await;
            assert_eq!(current(), Some(a));
        })
        .await;
    }
}
