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
