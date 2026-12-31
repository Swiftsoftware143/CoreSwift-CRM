//! Contacts management module.
//!
//! Full CRUD with tenant-scoped queries, search, and pagination.

pub mod fields;
pub mod handlers;
pub mod internal_handler;
pub mod lookup;
pub mod models;
pub mod source;

use uuid::Uuid;

/// Is `company_id` a company of `tenant_id`?
///
/// `contacts.company_id` carries the FK `contacts_company_id_fkey` (migration 087,
/// `ON DELETE SET NULL`). A foreign key proves a `companies` row with that id exists; it can not
/// prove the row belongs to the SAME tenant, so every writer of the column asks this first and
/// refuses the write instead of storing a link that resolves to another tenant's company (card
/// t_47698f73): the public `POST /api/contacts` and `PATCH /api/contacts/{id}` answer 404, the
/// two internal sync inserts answer 400.
///
/// Display precedence, because this is one half of a two-column pair and the pair has bitten
/// before: the free-text `contacts.company` is the employer the product renders and is the source
/// of truth (decision on t_fbb30c16). `company_id` is the machine-readable link — it is what
/// `src/webhook/actions.rs` emits in webhook payloads and what the contact score credits — and is
/// deliberately NOT resolved into the shell, so a contact whose `company` is empty shows no
/// employer even when `company_id` is set.
pub async fn company_of_tenant(
    db: &sqlx::PgPool,
    company_id: Uuid,
    tenant_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM companies WHERE id = $1 AND tenant_id = $2")
            .bind(company_id)
            .bind(tenant_id)
            .fetch_optional(db)
            .await?;
    Ok(found.is_some())
}

/// The NAME of a company of this tenant, or `None` when the id names nothing in it.
///
/// The same tenant gate as [`company_of_tenant`], returning the string the write doors need:
/// `contacts.company` (the free-text employer the product renders, decision t_fbb30c16) is kept
/// true for every row that names a `company_id`. Measured live 2026-12-08: a contact created with
/// only `company_id` sat in the Companies pane ("Acme Tire & Auto") while its own row rendered an
/// em dash in the Contacts tab, because nothing ever wrote the name into the column the tab reads.
/// The link stays the machine-readable half; this only stops the two halves disagreeing.
pub async fn company_name_of_tenant(
    db: &sqlx::PgPool,
    company_id: Uuid,
    tenant_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT name FROM companies WHERE id = $1 AND tenant_id = $2")
        .bind(company_id)
        .bind(tenant_id)
        .fetch_optional(db)
        .await
}

use crate::AppState;
use axum::{middleware, Router};

/// Build the contacts router with auth middleware.
pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/", axum::routing::get(handlers::list))
        .route("/", axum::routing::post(handlers::create))
        .route("/search", axum::routing::get(handlers::search))
        // ── THE CONTACT CUSTOM-FIELD MANAGER (2026-11-25) ──────────────────────────────────────────
        // The tables existed and 33 fields were defined on ZaarHub with no route to create, order or rename
        // one, because only the DEALS twin ever got a manager. A field created at any capture lands here, and
        // these routes are what an agent calls through `coreswift_api`.
        .route(
            "/custom-fields",
            axum::routing::get(fields::list_fields).post(fields::create_field),
        )
        .route(
            "/custom-fields/:id",
            axum::routing::patch(fields::update_field).delete(fields::retire_field),
        )
        // A contact's own values: GET returns FILLED ONLY (what a card renders), PUT sets or clears them.
        .route(
            "/:id/fields",
            axum::routing::get(fields::get_values).put(fields::set_values),
        )
        .route("/:id", axum::routing::get(handlers::get))
        // The contact's message timeline. Lives under the contacts path because that is the address a
        // reader expects, but the reader itself belongs to communications (it owns the messages table).
        .route(
            "/:id/timeline",
            axum::routing::get(crate::communications::handlers::contact_timeline),
        )
        // What this person has BOUGHT, and what they are worth so far (migration 246). The handlers
        // live in `products` because they own the `purchases` ledger, but the ADDRESS a reader
        // expects is the contact's own — and the console calls exactly this path
        // (`/api/contacts/<id>/lifetime-value`, `/api/contacts/<id>/purchases`). Registered inside
        // this router so it inherits the same auth + body-deadline layers as every contact route.
        .route(
            "/:id/purchases",
            axum::routing::get(crate::products::list_purchases)
                .post(crate::products::create_purchase),
        )
        // CORRECTING a recorded sale (2026-12-06). Without these two verbs the ledger was
        // append-only, so a refund or a mistyped amount could never be put right and the lifetime
        // figure stayed wrong for good.
        .route(
            "/:id/purchases/:purchase_id",
            axum::routing::patch(crate::products::update_purchase)
                .delete(crate::products::delete_purchase),
        )
        .route(
            "/:id/lifetime-value",
            axum::routing::get(crate::products::lifetime_value),
        )
        .route("/:id", axum::routing::patch(handlers::update))
        .route("/:id", axum::routing::delete(handlers::delete))
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}
