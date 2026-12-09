//! Tenant context — the ONE place the app knows whose data it is acting on.
//!
//! ARCHITECTURE.md rule 2 / D4 (kanban t_2d83618d, t_522c1af9). The scope lives in ONE task-local
//! that the DATABASE reads on every connection checkout (`src/db.rs::apply_scope`): every tenant
//! table carries `ENABLE` + `FORCE ROW LEVEL SECURITY` and one policy
//!
//! ```text
//! tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
//!   OR current_setting('app.service', true) = 'on'
//! ```
//!
//! so the value below IS the isolation boundary, not a convenience:
//!
//! * [`Scope::Tenant`] — one customer's request or job: only that tenant's rows exist.
//! * [`Scope::Service`] — cross-tenant system work BY DESIGN: boot backfills, the background
//!   workers, the public/anonymous routes, the internal (sibling-app) routes, the platform-admin
//!   console.
//! * [`Scope::Deny`] — a request whose credential names no usable tenant. It matches NOTHING.
//!   This is the fail-closed default; there is deliberately no "unset means everything".
//!
//! A task with NO scope at all is also fail-closed. A `tokio::spawn` does NOT inherit a task-local,
//! which is why request-path call sites use [`spawn_scoped`]: it copies the scope of the task that
//! spawned the work. A fire-and-forget delivery that silently lost its tenant would quietly
//! deliver nothing, so carrying the scope is the only safe default.

use uuid::Uuid;

use crate::errors::AppError;

/// What database rows a task may see. See the module docs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// One tenant: only this tenant's rows exist.
    Tenant(Uuid),
    /// Cross-tenant system work, by declaration.
    Service,
    /// No usable tenant: nothing is visible.
    Deny,
}

tokio::task_local! {
    /// The scope this async task is acting under. No value = fail closed.
    static SCOPE: Scope;
}

/// Run `future` under `scope`.
pub async fn run<F>(scope: Scope, future: F) -> F::Output
where
    F: std::future::Future,
{
    SCOPE.scope(scope, future).await
}

/// Run `future` for one tenant. `None` = a caller that named no usable tenant → fail closed.
pub async fn scope<F>(tenant: Option<Uuid>, future: F) -> F::Output
where
    F: std::future::Future,
{
    let s = match tenant {
        Some(t) => Scope::Tenant(t),
        None => Scope::Deny,
    };
    SCOPE.scope(s, future).await
}

/// Run `future` in the SERVICE scope — cross-tenant system work (boot backfills, background
/// workers, public/anonymous routes, internal sibling-app routes, the platform-admin console).
/// Never wrap a customer request in this.
pub async fn service<F>(future: F) -> F::Output
where
    F: std::future::Future,
{
    SCOPE.scope(Scope::Service, future).await
}

/// The tenant this task is acting for, if any. Never panics and never invents a value.
pub fn current() -> Option<Uuid> {
    match SCOPE.try_with(|s| *s) {
        Ok(Scope::Tenant(t)) => Some(t),
        _ => None,
    }
}

/// Is this task in the service (cross-tenant) scope?
pub fn in_service() -> bool {
    matches!(SCOPE.try_with(|s| *s), Ok(Scope::Service))
}

/// The scope of THIS task, or `Deny` when there is none. Read by the connection hook.
pub fn current_scope() -> Scope {
    SCOPE.try_with(|s| *s).unwrap_or(Scope::Deny)
}

/// The tenant, or a refusal.
///
/// This is what a database writer calls when it must not run unscoped: "I have no tenant here"
/// must be a 500/400, never a query that runs across every workspace.
pub fn require() -> Result<Uuid, AppError> {
    current().ok_or_else(|| {
        AppError::Internal(
            "no tenant context on this task: refusing to run an unscoped database operation".into(),
        )
    })
}

/// `tokio::spawn`, carrying THIS task's scope into the new task.
///
/// A task-local is not inherited across `tokio::spawn`; without this a fire-and-forget delivery
/// spawned from a tenant request would run fail-closed and quietly send nothing. Every
/// request-path spawn in this app goes through here.
pub fn spawn_scoped<F>(future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    let s = current_scope();
    tokio::spawn(run(s, future))
}

/// `tokio::spawn` in the SERVICE scope — for the system loops started at boot (the client-portal
/// sweep, the workers, the reminder/campaign/SLA ticks). Never for request-derived work.
pub fn spawn_service<F>(future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(run(Scope::Service, future))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outside_a_scope_there_is_no_tenant() {
        assert_eq!(current(), None, "default must be fail-closed");
        assert_eq!(current_scope(), Scope::Deny);
        assert!(require().is_err(), "require must refuse without context");
        assert!(!in_service());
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
    async fn scope_none_is_deny_not_service() {
        scope(None, async {
            assert_eq!(current_scope(), Scope::Deny);
            assert!(!in_service());
        })
        .await;
    }

    #[tokio::test]
    async fn service_scope_is_explicit() {
        service(async {
            assert!(in_service());
            assert_eq!(current(), None);
        })
        .await;
        assert!(!in_service());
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

    #[tokio::test]
    async fn a_spawned_task_carries_the_scope() {
        let t = Uuid::new_v4();
        let seen = scope(Some(t), async {
            spawn_scoped(async { current() }).await.ok().flatten()
        })
        .await;
        assert_eq!(seen, Some(t), "spawn_scoped must carry the tenant");
    }

    #[tokio::test]
    async fn a_bare_spawn_is_fail_closed() {
        let t = Uuid::new_v4();
        let seen = scope(Some(t), async {
            tokio::spawn(async { current_scope() }).await.expect("join")
        })
        .await;
        assert_eq!(seen, Scope::Deny, "a bare spawn must not inherit a tenant");
    }
}
