//! Runs the wizard by itself with pretend CoreSwift tables: see INSTALL.md.
use axum::{extract::Request, middleware::{from_fn, Next}};
#[tokio::main]
async fn main() {
    let pool = sqlx::PgPool::connect(&std::env::var("DATABASE_URL").expect("DATABASE_URL")).await.unwrap();
    println!("schema problems: {:?}", coreswift_import::verify(&pool).await.unwrap());
    coreswift_import::resume(&pool).await.unwrap();
    let app = coreswift_import::router(pool).layer(from_fn(|mut r: Request, n: Next| async move {
        r.extensions_mut().insert(coreswift_import::Account { tenant_id: uuid::Uuid::from_u128(1), user_id: None });
        n.run(r).await
    }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:8099").await.unwrap();
    println!("http://127.0.0.1:8099/import");
    axum::serve(l, app).await.unwrap();
}
