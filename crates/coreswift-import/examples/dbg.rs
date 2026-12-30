// Scratch: why does an insert fail? Prints the real database error the importer masks.
use std::collections::BTreeMap;
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let url = std::env::var("DATABASE_URL")?;
    let pool = sqlx::PgPool::connect(&url).await?;
    let schema = format!("dbg{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&pool)
        .await?;
    let s2 = schema.clone();
    let p2 = sqlx::postgres::PgPoolOptions::new()
        .after_connect(move |c, _| {
            let q = format!("SET search_path={s2}");
            Box::pin(async move {
                sqlx::Executor::execute(&mut *c, q.as_str()).await?;
                Ok(())
            })
        })
        .connect(&url)
        .await?;
    sqlx::raw_sql(include_str!("../tests/coreswift_stub.sql"))
        .execute(&p2)
        .await?;
    sqlx::raw_sql(include_str!("../migrations/0001_import_tables.sql"))
        .execute(&p2)
        .await?;
    let tenant = uuid::Uuid::new_v4();
    let mut v: BTreeMap<String, String> = BTreeMap::new();
    v.insert("email".into(), "ana@example.com".into());
    v.insert("first_name".into(), "Ana".into());
    let mut c = p2.acquire().await?;
    match coreswift_import::schema::insert_contact(&mut c, tenant, &v).await {
        Ok(x) => println!("insert ok: {:?}", x),
        Err(e) => println!("insert ERR: {e}"),
    }
    Ok(())
}
