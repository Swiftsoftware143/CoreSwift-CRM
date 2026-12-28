pub mod handlers;
pub mod internal_handler;
pub mod models;
pub mod temperature;
pub mod triggers;

use crate::AppState;
use axum::{middleware, Router};

/// The tag arms, WITHOUT a credential layer.
///
/// Split out of [`router`] for the `/api/v1` surface (kanban t_21b29b36): that door admits an issued
/// API key OR a console session at ONE middleware, so it cannot carry `auth_middleware` on top. Both
/// mounts therefore serve the SAME handlers — one code path, so a key can never reach a capability
/// the console lacks or vice versa.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/categories", axum::routing::get(handlers::list_categories))
        .route(
            "/categories",
            axum::routing::post(handlers::create_category),
        )
        .route(
            "/categories/:id",
            axum::routing::patch(handlers::update_category),
        )
        .route(
            "/categories/:id",
            axum::routing::delete(handlers::delete_category),
        )
        .route("/", axum::routing::get(handlers::list_tags))
        .route("/", axum::routing::post(handlers::create_tag))
        .route("/:id", axum::routing::get(handlers::get_tag))
        .route(
            "/:id/attached",
            axum::routing::get(handlers::get_tag_attached),
        )
        .route("/:id", axum::routing::patch(handlers::update_tag))
        .route("/:id", axum::routing::delete(handlers::delete_tag))
        .route("/assign", axum::routing::post(handlers::assign_tag))
        .route("/assign/:id", axum::routing::delete(handlers::unassign_tag))
        .route(
            "/entity/:entity_type/:entity_id",
            axum::routing::get(handlers::get_entity_tags),
        )
}

/// The console's tags router: [`routes`] plus the session gate and the body-read deadline.
pub fn router(state: AppState) -> Router<AppState> {
    routes()
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}

/// The ONE spelling of a tag the product maintains a name for (kanban t_7da77ddf).
///
/// `Churned` is an accepted ALIAS of `Dead`, never a second lifecycle state: a dead lead has one
/// tag and one list. Every write that applies a tag by name passes through here, so a caller that
/// still says "Churned" (an old automation, a saved template, a hand-typed console value) lands on
/// the `Dead` tag instead of minting a third spelling.
pub fn canonical_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.eq_ignore_ascii_case("churned") {
        "Dead".to_string()
    } else {
        trimmed.to_string()
    }
}

/// The workspace's tag whose name matches `name` up to the shared normalisation key
/// (`Takes Surveys` == `takes_surveys` == `takes-surveys`), or `None` when the account has no such
/// tag.
///
/// ONE lookup for every door that resolves a tag BY NAME (the hub lead intake, the capture
/// sources, the booking / template apply-by-name path): a bare `lower(btrim(name))` lookup left
/// `Takes Surveys` and `takes-surveys` as TWO rows on the same account, so a campaign trigger
/// wired to the tag the operator already had never saw a push that spelled it the other way (and
/// the contact collected a duplicate near-identical tag every round). An EXACT case-insensitive
/// match still wins first, so the spelling already on record is the one that answers.
pub async fn find_by_name_key(
    db: &sqlx::PgPool,
    tenant_id: uuid::Uuid,
    name: &str,
) -> Result<Option<uuid::Uuid>, sqlx::Error> {
    if let Some(id) = sqlx::query_scalar::<_, uuid::Uuid>(
        "SELECT id FROM tags WHERE tenant_id = $1 AND lower(btrim(name)) = lower(btrim($2)) LIMIT 1",
    )
    .bind(tenant_id)
    .bind(name)
    .fetch_optional(db)
    .await?
    {
        return Ok(Some(id));
    }
    let key = crate::security::tag_name::key(name);
    if key.is_empty() {
        return Ok(None);
    }
    let pairs: Vec<(uuid::Uuid, String)> =
        sqlx::query_as("SELECT id, name FROM tags WHERE tenant_id = $1")
            .bind(tenant_id)
            .fetch_all(db)
            .await?;
    Ok(pairs
        .into_iter()
        .find(|(_, n)| crate::security::tag_name::key(n) == key)
        .map(|(id, _)| id))
}

/// Apply a tag to one record BY NAME, idempotently, with the module's own fan-out.
///
/// Written for the booking path (ZaarHub CEO, 2026-11-25): a booking creates a CRM contact and must land on
/// the "‹City› - Sponsors" list, which is a dynamic list whose rule is that same tag. Doing it with a raw
/// INSERT would put the contact on the list only when somebody pressed Evaluate, because the list refresh
/// and the TagAdded automations hang off the fan-out below.
///
/// Refuses quietly (returns Ok(None)) when the account has no such tag: a booking must never fail because
/// a calendar names a tag that was renamed or deleted, and inventing the tag here would fork the vocabulary
/// the operator maintains by hand.
pub async fn apply_by_name(
    db: &sqlx::PgPool,
    tenant_id: uuid::Uuid,
    entity_type: &str,
    entity_id: uuid::Uuid,
    name: &str,
    actor: Option<uuid::Uuid>,
) -> Result<Option<uuid::Uuid>, crate::errors::AppError> {
    let tag_name = canonical_name(name);
    if tag_name.is_empty() {
        return Ok(None);
    }
    let tag_id: Option<uuid::Uuid> = find_by_name_key(db, tenant_id, &tag_name)
        .await
        .map_err(crate::errors::AppError::Database)?;
    let Some(tag_id) = tag_id else {
        tracing::warn!(tenant = %tenant_id, tag = %tag_name,
            "booking named a tag this account does not have; no tag applied");
        return Ok(None);
    };
    // THE TEMPERATURE RULE (kanban t_6eb0d9fc): the hottest tag wins — a warm tag can never cool
    // a hot contact. The database trigger (migration 309) skips the row anyway; refusing here
    // keeps the caller's return value honest (Ok(None) = nothing was applied).
    if temperature::is_temperature(&tag_name) {
        let existing = temperature::assigned_names(db, tenant_id, entity_type, entity_id).await?;
        if let Some(hotter) = temperature::hotter_present(&existing, &tag_name) {
            tracing::debug!(tenant = %tenant_id, incoming = %tag_name, hotter = %hotter,
                "temperature rule: a hotter tag is already assigned; the cooler one was not applied");
            return Ok(None);
        }
    }
    sqlx::query(
        "INSERT INTO tag_assignments(id, tag_id, entity_type, entity_id, tenant_id, assigned_by)
         VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING",
    )
    .bind(uuid::Uuid::new_v4())
    .bind(tag_id)
    .bind(entity_type)
    .bind(entity_id)
    .bind(tenant_id)
    .bind(actor)
    .execute(db)
    .await?;
    // The fan-out: TagAdded automations, then the dynamic lists (a list whose rule is this tag must gain the
    // member now, not when somebody presses Evaluate).
    crate::automation::engine::fire_tag_trigger(
        db,
        tenant_id,
        entity_type,
        entity_id,
        tag_id,
        "TagAdded",
    )
    .await;
    crate::lists::evaluator::refresh_dynamic_lists(db, tenant_id).await;
    Ok(Some(tag_id))
}

/// Apply a tag by name, CREATING it when the account does not have it yet.
///
/// `apply_by_name` refuses a name it cannot find, which is right for a hand-typed name on a booking form
/// (a typo should not mint a tag) but wrong for a CAPTURE TEMPLATE: `{product} lead` expands to
/// "Full Takeover lead", and an owner cannot pre-create every product-by-temperature combination that
/// will ever be sold. The CRM convention is that assigning an unknown tag creates it, and a template
/// that silently does nothing is the failure David reported: "they will get tagged with the product they
/// purchase" — which cannot work if the tag has to exist first.
///
/// A tag created this way inherits the category of the account's existing tag with the same word
/// (trigger `tags_inherit_category_trg`, migration 229), so naming a temperature tag "Hot" when a
/// "hot" already sits in an exclusive group joins that group instead of standing beside it. A word
/// the account has never seen stays uncategorised and cannot join an exclusive group by accident.
pub async fn apply_or_create_by_name(
    db: &sqlx::PgPool,
    tenant_id: uuid::Uuid,
    entity_type: &str,
    entity_id: uuid::Uuid,
    name: &str,
    actor: Option<uuid::Uuid>,
) -> Result<Option<uuid::Uuid>, crate::errors::AppError> {
    let tag_name = canonical_name(name);
    if tag_name.is_empty() {
        return Ok(None);
    }
    let mut existing: Option<uuid::Uuid> = find_by_name_key(db, tenant_id, &tag_name)
        .await
        .map_err(crate::errors::AppError::Database)?;
    // A temperature tag the account does not have yet is a DEFAULT tag: seed the canonical set
    // (name, colour, exclusive group) instead of minting a bare uncategorised row.
    if existing.is_none() && temperature::is_temperature(&tag_name) {
        if let Err(e) = temperature::seed_for_tenant(db, tenant_id).await {
            tracing::warn!(tenant = %tenant_id, error = %e,
                "default temperature tags could not be seeded on demand");
        }
        existing = find_by_name_key(db, tenant_id, &tag_name)
            .await
            .map_err(crate::errors::AppError::Database)?;
    }
    if existing.is_none() {
        sqlx::query(
            "INSERT INTO tags (id, tenant_id, name) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
        )
        .bind(uuid::Uuid::new_v4())
        .bind(tenant_id)
        .bind(&tag_name)
        .execute(db)
        .await?;
    }
    apply_by_name(db, tenant_id, entity_type, entity_id, &tag_name, actor).await
}

/// REMOVE a tag BY NAME from one record — the mirror of [`apply_by_name`].
///
/// Written for the contact writer's `remove_tags` arm (kanban t_6eb0d9fc): FunnelSwift's tag sync
/// sends the lead's full current tag list in `tags` plus the names taken off in `remove_tags`. The
/// deletion is tenant-scoped and fires `TagRemoved` per tag that was actually assigned, so the
/// automation that listens for the removal runs exactly as it does for the console's unassign.
/// Names the account does not have (or a record that did not carry them) are a quiet no-op.
pub async fn remove_by_name(
    db: &sqlx::PgPool,
    tenant_id: uuid::Uuid,
    entity_type: &str,
    entity_id: uuid::Uuid,
    names: &[String],
) -> Result<usize, crate::errors::AppError> {
    let mut removed = 0usize;
    for raw in names {
        if raw.trim().is_empty() {
            continue;
        }
        let name = crate::security::tag_name::normalize_or_validation(raw)?;
        let tag_id: Option<uuid::Uuid> = find_by_name_key(db, tenant_id, &name)
            .await
            .map_err(crate::errors::AppError::Database)?;
        let Some(tag_id) = tag_id else {
            continue;
        };
        let r = sqlx::query(
            "DELETE FROM tag_assignments
              WHERE tenant_id = $1 AND tag_id = $2 AND entity_type = $3 AND entity_id = $4",
        )
        .bind(tenant_id)
        .bind(tag_id)
        .bind(entity_type)
        .bind(entity_id)
        .execute(db)
        .await
        .map_err(crate::errors::AppError::Database)?;
        if r.rows_affected() > 0 {
            removed += r.rows_affected() as usize;
            crate::automation::engine::fire_tag_trigger(
                db,
                tenant_id,
                entity_type,
                entity_id,
                tag_id,
                "TagRemoved",
            )
            .await;
            crate::lists::evaluator::refresh_dynamic_lists(db, tenant_id).await;
        }
    }
    Ok(removed)
}
