// Proof 2 of the importer's INSTALL.md: "verify returns an empty list".
//
//   DATABASE_URL=<a database with CoreSwift's schema + migrations/0001_import_tables.sql> \
//     cargo run --example verify
//
// Prints the list CoreSwift's startup check would log. Empty list = the wizard matches the database.
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let url = std::env::var("DATABASE_URL")?;
    let pool = sqlx::PgPool::connect(&url).await?;
    let problems = coreswift_import::verify(&pool).await?;
    if problems.is_empty() {
        println!("verify: OK — the importer matches this database (0 problems)");
    } else {
        println!("verify: {} problem(s):", problems.len());
        for p in &problems {
            println!("  - {p}");
        }
        std::process::exit(2);
    }
    Ok(())
}
