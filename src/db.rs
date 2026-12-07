//! Database connection and pool setup.
//!
//! Provides PostgreSQL connection pooling and Redis connection management.

use redis::aio::ConnectionManager;
use sqlx::postgres::PgPoolOptions;

/// Connect to PostgreSQL and return a connection pool.
/// Uses configurable min/max connections. Defaults to 5/20.
pub async fn connect(
    database_url: &str,
    min_connections: u32,
    max_connections: u32,
) -> Result<sqlx::PgPool, anyhow::Error> {
    let pool = PgPoolOptions::new()
        .min_connections(min_connections)
        .max_connections(max_connections)
        // M7 (ARCHITECTURE.md rule 2): every connection starts with app.tenant_id EMPTY. The empty
        // value is what makes a future row-level-security policy fail CLOSED — a query that runs
        // without the context set sees nothing, instead of falling back to every workspace. The
        // value is per-connection and never inherited from a previous request.
        .after_connect(|conn, _meta| {
            Box::pin(async move {
                sqlx::query("SELECT set_config('app.tenant_id', '', false)")
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect(database_url)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to connect to PostgreSQL: {}", e))?;

    tracing::info!(
        "Connected to PostgreSQL (pool: {}/{})",
        min_connections,
        max_connections
    );

    // Fail-closed is a CLAIM until it is read back: prove the default on a real pooled connection
    // at boot, so a future edit that removes the after_connect hook is visible in the log of the
    // very deploy that removed it.
    match sqlx::query_scalar::<_, Option<String>>("SELECT current_setting('app.tenant_id', true)")
        .fetch_one(&pool)
        .await
    {
        Ok(Some(v)) if v.is_empty() => {
            tracing::info!("tenant context: fail-closed default in place (app.tenant_id is empty)")
        }
        Ok(other) => tracing::error!(
            value = ?other,
            "tenant context: app.tenant_id default is NOT empty — row-level security would not fail closed"
        ),
        Err(e) => {
            tracing::error!(error = %e, "tenant context: could not read app.tenant_id default")
        }
    }
    Ok(pool)
}

/// Connect to Redis and return a connection manager.
pub async fn connect_redis(redis_url: &str) -> Result<ConnectionManager, anyhow::Error> {
    let client = redis::Client::open(redis_url)
        .map_err(|e| anyhow::anyhow!("Failed to create Redis client: {}", e))?;

    let conn = ConnectionManager::new(client)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to connect to Redis: {}", e))?;

    tracing::info!("Connected to Redis");
    Ok(conn)
}
