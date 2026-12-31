//! Needs a throwaway Postgres: DATABASE_URL=postgres://... cargo test
use axum::{extract::Request, http::HeaderMap, middleware::{from_fn, Next}};
use serde_json::{json, Value};
use sqlx::{postgres::PgPoolOptions, Executor, PgPool};
use std::io::Write;
use uuid::Uuid;

struct App { pool: PgPool, url: String, http: reqwest::Client, tenant: Uuid }
impl App {
    async fn new() -> Self {
        let base = std::env::var("DATABASE_URL").expect("set DATABASE_URL");
        let schema = format!("t{}", Uuid::new_v4().simple());
        let s = schema.clone();
        let admin = PgPool::connect(&base).await.unwrap();
        admin.execute(format!("CREATE SCHEMA {schema}").as_str()).await.unwrap();
        let pool = PgPoolOptions::new().after_connect(move |c, _| { let q = format!("SET search_path={s}"); Box::pin(async move { c.execute(q.as_str()).await?; Ok(()) }) }).connect(&base).await.unwrap();
        pool.execute(include_str!("coreswift_stub.sql")).await.unwrap();
        pool.execute(include_str!("../migrations/0001_import_tables.sql")).await.unwrap();
        // Stand-in for CoreSwift's login: the account comes from a header.
        let app = coreswift_import::router(pool.clone()).layer(from_fn(|h: HeaderMap, mut r: Request, n: Next| async move {
            if let Some(t) = h.get("x-tenant") { r.extensions_mut().insert(coreswift_import::Account { tenant_id: t.to_str().unwrap().parse().unwrap(), user_id: None }); }
            n.run(r).await
        }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/imports", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        App { pool, url, http: reqwest::Client::builder().no_proxy().build().unwrap(), tenant: Uuid::new_v4() }
    }
    async fn req(&self, m: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut r = self.http.request(m.parse().unwrap(), format!("{}{path}", self.url)).header("x-tenant", self.tenant.to_string());
        if let Some(b) = body { r = r.json(&b) }
        let r = r.send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
    async fn upload(&self, platform: &str, name: &str, bytes: impl Into<Vec<u8>>) -> (u16, Value) {
        let f = reqwest::multipart::Form::new().text("platform", platform.to_string()).part("file", reqwest::multipart::Part::bytes(bytes.into()).file_name(name.to_string()));
        let r = self.http.post(&self.url).header("x-tenant", self.tenant.to_string()).multipart(f).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }
    async fn wait(&self, id: &str) -> Value {
        for _ in 0..600 {
            let j = self.req("GET", &format!("/{id}"), None).await.1;
            if !["running", "undoing"].contains(&j["status"].as_str().unwrap()) { return j }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("import never finished")
    }
    /// Upload, accept the suggested mapping, preview, import.
    async fn import(&self, platform: &str, csv: &str, settings: Value) -> (String, Value, Value) {
        let (s, j) = self.upload(platform, "x.csv", csv).await;
        assert_eq!(s, 200, "{j}");
        let id = j["id"].as_str().unwrap().to_string();
        let (s, p) = self.req("PUT", &format!("/{id}/mapping"), Some(json!({ "columns": [], "settings": settings }))).await;
        assert_eq!(s, 200, "{p}");
        assert_eq!(self.req("POST", &format!("/{id}/start"), None).await.0, 200);
        let r = self.wait(&id).await;
        assert_eq!(r["status"], "done", "{r}");
        (id, p, r)
    }
    async fn one<T>(&self, q: &str) -> T where T: Send + Unpin + sqlx::Type<sqlx::Postgres> + for<'a> sqlx::Decode<'a, sqlx::Postgres> { sqlx::query_scalar(q).fetch_one(&self.pool).await.unwrap() }
    async fn text(&self, q: &str) -> Option<String> { self.one(q).await }
    /// A contact that was already in the account. Consent is written where CoreSwift keeps it:
    /// `unsubscribed` is a row in `email_suppressions` (and `sms_opt_in=false`), anything else is
    /// left as CoreSwift starts it.
    async fn seed(&self, first: Option<&str>, email: Option<&str>, phone: Option<&str>, status: &str) -> Uuid {
        let id: Uuid = sqlx::query_scalar("INSERT INTO contacts (tenant_id,first_name,email,phone) VALUES ($1,$2,$3,$4) RETURNING id").bind(self.tenant).bind(first).bind(email).bind(phone).fetch_one(&self.pool).await.unwrap();
        if status == "unsubscribed" {
            // Email only: CoreSwift's SMS consent is its own flag and this seed says nothing about it.
            sqlx::query("INSERT INTO email_suppressions (tenant_id,address,mail_class,reason,source) VALUES ($1,lower($2),'all','manual','test')").bind(self.tenant).bind(email).execute(&self.pool).await.unwrap();
        }
        id
    }
}
fn action<'a>(j: &'a Value, header: &str) -> &'a Value { &j["columns"].as_array().unwrap().iter().find(|c| c["header"] == header).unwrap()["action"] }

#[tokio::test]
async fn schema_check_names_what_is_wrong() {
    let a = App::new().await;
    assert!(coreswift_import::verify(&a.pool).await.unwrap().is_empty());
    a.pool.execute("ALTER TABLE contacts RENAME job_title TO title; DROP TABLE tag_assignments").await.unwrap();
    let p = coreswift_import::verify(&a.pool).await.unwrap();
    assert!(p.contains(&"column `contacts.job_title` not found".into()) && p.contains(&"table `tag_assignments` not found".into()), "{p:?}");
}

#[tokio::test]
async fn maps_known_columns_and_creates_fields_for_the_rest() {
    let a = App::new().await;
    sqlx::query("INSERT INTO contact_custom_fields (tenant_id,key,label,field_type) VALUES ($1,'favorite_color','Favorite Color','text')").bind(a.tenant).execute(&a.pool).await.unwrap();
    let csv = "Record ID,First Name,Last Name,Email,Mobile Phone Number,Phone Number,favorite color,Renewal Date,Deal Size,VIP,SSN,Blank\n\
               0012,Ana,Diaz,ANA@Example.com,407-555-0101,(407) 555-0100,Blue,12/31/2026,\"$1,200\",Yes,123-45-6789,\n\
               0013,Bo,Lee,bo@example.com,,407.555.0102,Red,1/5/2027,50,No,,\n";
    let (_, j) = a.upload("hubspot", "x.csv", csv).await;
    assert_eq!(action(&j, "Phone Number")["field"], "phone");
    assert_eq!(action(&j, "Mobile Phone Number")["to"], "new_custom", "second phone is kept as its own field");
    assert_eq!(action(&j, "favorite color")["to"], "custom");
    assert_eq!(action(&j, "Record ID")["kind"], "text");
    assert_eq!(action(&j, "Renewal Date")["kind"], "date");
    assert_eq!(action(&j, "Deal Size")["kind"], "number");
    assert_eq!(action(&j, "VIP")["kind"], "yes_no");
    assert_eq!(action(&j, "SSN")["to"], "skip");
    assert_eq!(action(&j, "Blank")["to"], "skip");
    assert_eq!(a.one::<i64>("SELECT count(*) FROM contact_custom_fields").await, 1, "uploading alone creates nothing");

    let (id, p, r) = a.import("hubspot", csv, json!({ "tag": "Imported from HubSpot" })).await;
    assert_eq!((p["new"].as_i64(), r["created"].as_i64(), r["new_fields"].as_i64()), (Some(2), Some(2), Some(5)));
    assert_eq!(a.text("SELECT phone FROM contacts WHERE email='ana@example.com'").await.unwrap(), "+14075550100");
    let v = |f: &str| format!("SELECT value FROM contact_field_values v JOIN contact_custom_fields f ON f.id=v.field_id JOIN contacts c ON c.id=v.contact_id WHERE c.first_name='Ana' AND f.label ILIKE '{f}'");
    assert_eq!(a.text(&v("Renewal Date")).await.unwrap(), "2026-12-31");
    assert_eq!(a.text(&v("Deal Size")).await.unwrap(), "1200");
    assert_eq!(a.text(&v("Record ID")).await.unwrap(), "0012");
    assert_eq!(a.text(&v("Favorite Color")).await.unwrap(), "Blue");
    assert!(a.one::<bool>("SELECT file IS NULL FROM import_jobs WHERE status='done'").await, "upload is deleted afterwards");

    // Same file again: nothing changes, no second set of fields.
    let (_, _, r) = a.import("hubspot", csv, json!({ "tag": "Imported from HubSpot" })).await;
    assert_eq!((r["created"].as_i64(), r["updated"].as_i64(), r["unchanged"].as_i64()), (Some(0), Some(0), Some(2)));
    assert_eq!(a.one::<i64>("SELECT count(*) FROM contact_custom_fields").await, 6);

    a.req("POST", &format!("/{id}/undo"), None).await;
    assert_eq!(a.wait(&id).await["status"], "undone");
    let left: (i64, i64, i64) = sqlx::query_as("SELECT (SELECT count(*) FROM contacts),(SELECT count(*) FROM tags),(SELECT count(*) FROM contact_custom_fields)").fetch_one(&a.pool).await.unwrap();
    assert_eq!(left, (0, 0, 1), "undo leaves only the field that was there before");
}

#[tokio::test]
async fn too_many_extra_columns_wait_for_a_choice() {
    let a = App::new().await;
    let h: Vec<_> = (0..60).map(|i| format!("Extra {i}")).collect();
    let v: Vec<_> = (0..60).map(|i| format!("v{i}")).collect();
    let (_, j) = a.upload("hubspot", "x.csv", format!("Email,{}\na@b.co,{}\n", h.join(","), v.join(","))).await;
    let n = |r: &str| j["columns"].as_array().unwrap().iter().filter(|c| c["reason"] == r).count();
    assert_eq!((n("new_custom"), n("over_limit")), (40, 20));
}

#[tokio::test]
async fn duplicates_fill_blanks_and_shared_phones_stay_separate() {
    let a = App::new().await;
    let kept = a.seed(Some("Robert"), Some("Rob@Example.com"), None, "unknown").await;
    let by_phone = a.seed(Some("Kim"), None, Some("407-555-0199"), "unknown").await;
    a.seed(Some("Pat"), Some("pat@example.com"), Some("(407) 555-0150"), "unknown").await;
    let csv = "First Name,Email,Phone,City\nBob,rob@example.com,4075550111,Orlando\nKimberly,kim@example.com,4075550199,Tampa\nSam,sam@example.com,4075550150,Miami\nSam,SAM@example.com,,\n";
    let (id, p, r) = a.import("other", csv, json!({})).await;
    assert_eq!((p["new"].as_i64(), p["existing"].as_i64(), p["repeats"].as_i64()), (Some(1), Some(2), Some(1)));
    assert_eq!((r["created"].as_i64(), r["updated"].as_i64(), r["unchanged"].as_i64()), (Some(1), Some(2), Some(1)), "preview matches what happened");
    let g = |id: Uuid| format!("SELECT concat_ws('|',first_name,email,phone,city) FROM contacts WHERE id='{id}'");
    assert_eq!(a.text(&g(kept)).await.unwrap(), "Robert|Rob@Example.com|+14075550111|Orlando");
    assert_eq!(a.text(&g(by_phone)).await.unwrap(), "Kim|kim@example.com|407-555-0199|Tampa");

    // Someone edits a filled value; undo must not wipe their edit.
    sqlx::query("UPDATE contacts SET city='Winter Park', updated_at=now() WHERE id=$1").bind(kept).execute(&a.pool).await.unwrap();
    sqlx::query("UPDATE contacts SET city='Doral', updated_at=now() WHERE first_name='Sam'").execute(&a.pool).await.unwrap();
    a.req("POST", &format!("/{id}/undo"), None).await;
    assert_eq!(a.wait(&id).await["kept"], 1, "Sam was edited after the import, so he stays");
    assert_eq!(a.text(&g(kept)).await.unwrap(), "Robert|Rob@Example.com|Winter Park");
    assert_eq!(a.text(&g(by_phone)).await.unwrap(), "Kim|407-555-0199");

    let (_, _, r) = a.import("other", "First Name,Email\nBob,rob@example.com\n,pat@example.com\n", json!({ "duplicates": "overwrite" })).await;
    assert_eq!((r["updated"].as_i64(), r["unchanged"].as_i64()), (Some(1), Some(1)));
    assert_eq!(a.one::<i64>("SELECT count(*) FROM contacts WHERE first_name IN ('Bob','Pat')").await, 2, "blank never replaces a value");
}

#[tokio::test]
async fn opt_outs_always_carry_over_and_nobody_is_resubscribed() {
    let a = App::new().await;
    a.seed(Some("Out"), Some("out@x.co"), None, "unsubscribed").await;
    a.seed(Some("Was"), Some("was@x.co"), None, "subscribed").await;
    let csv = "Email,DND,Unsubscribed from all email,Email Opt In\nout@x.co,,,yes\nwas@x.co,,true,\ndnd@x.co,TRUE,,\nodd@x.co,permanently,,\nplain@x.co,false,,\nyes@x.co,,,yes\nboth@x.co,,yes,yes\n";
    let (id, _, _) = a.import("highlevel", csv, json!({ "duplicates": "skip" })).await;
    // CoreSwift's own truth: email is opted out when there is a suppression row (no row = email is
    // allowed — CoreSwift has no separate "subscribed" marker), SMS is the sms_opt_in boolean.
    let s = |e: &str| format!("SELECT (CASE WHEN EXISTS (SELECT 1 FROM email_suppressions p WHERE p.tenant_id=c.tenant_id AND lower(p.address)=lower(c.email)) THEN 'unsubscribed' ELSE 'unknown' END)||'/'||CASE WHEN c.sms_opt_in IS TRUE THEN 'subscribed' WHEN c.sms_opt_in IS FALSE THEN 'unsubscribed' ELSE 'unknown' END FROM contacts c WHERE c.email='{e}@x.co'");
    for (e, want) in [("out", "unsubscribed/unknown"), ("was", "unsubscribed/unknown"), ("dnd", "unsubscribed/unsubscribed"), ("odd", "unsubscribed/unsubscribed"), ("plain", "unknown/unknown"), ("yes", "unknown/unknown"), ("both", "unsubscribed/unknown")] {
        assert_eq!(a.text(&s(e)).await.unwrap(), want, "{e}");
    }
    a.req("POST", &format!("/{id}/undo"), None).await;
    a.wait(&id).await;
    assert_eq!(a.text(&s("was")).await.unwrap(), "unsubscribed/unknown", "undo keeps an opt-out");
    a.import("mailchimp", "Email Address,UNSUB_TIME\nmc@x.co,2025-03-01 10:00:00\n", json!({})).await;
    assert_eq!(a.text(&s("mc")).await.unwrap(), "unsubscribed/unknown");
}

#[tokio::test]
async fn automations_are_held_until_released() {
    let a = App::new().await;
    let old = a.seed(Some("Old"), Some("old@x.co"), None, "unknown").await;
    let (id, _, _) = a.import("other", "Email,Tags\nold@x.co,\"VIP; Lead\"\nnew@x.co,vip\n", json!({})).await;
    let hold = |c: &str, t: &str| format!("SELECT import_on_hold((SELECT id FROM contacts WHERE email='{c}@x.co'){t})");
    let vip = ",(SELECT id FROM tags WHERE name='VIP')";
    assert!(a.one::<bool>(&hold("new", "")).await);
    assert!(!a.one::<bool>(&hold("old", "")).await, "an existing contact's running automations are not paused");
    assert!(a.one::<bool>(&hold("old", vip)).await, "but the imported tag must not trigger one");
    assert_eq!(a.one::<i64>("SELECT count(*) FROM tags").await, 2, "tags match regardless of capitals");
    assert_eq!(a.req("POST", &format!("/{id}/release"), None).await.0, 200);
    assert!(!a.one::<bool>(&hold("new", "")).await && !a.one::<bool>(&hold("old", vip)).await);
    let _ = old;
}

#[tokio::test]
async fn bad_rows_are_reported_not_fatal() {
    let a = App::new().await;
    a.pool.execute("ALTER TABLE contacts ADD CHECK (city <> 'Nowhere')").await.unwrap();
    sqlx::query("INSERT INTO contact_custom_fields (tenant_id,key,label,field_type) VALUES ($1,'age','Age','number')").bind(a.tenant).execute(&a.pool).await.unwrap();
    let csv = "Name,Email,Phone,City,Age,Memo\nAda Lovelace King,not-an-email,407-555-0100 x12,Orlando,36,ok\n,,,Miami,,=cmd()\nBad Row,b@x.co,,Nowhere,,\nCy,c@x.co,12345,,forty,\n";
    let (id, p, r) = a.import("other", csv, json!({})).await;
    assert_eq!(p["skipped"], 1);
    assert_eq!((r["created"].as_i64(), r["skipped"].as_i64()), (Some(2), Some(2)));
    assert_eq!(a.text("SELECT first_name||'|'||last_name||'|'||phone FROM contacts WHERE first_name='Ada'").await.unwrap(), "Ada|Lovelace King|+14075550100");
    assert_eq!(a.text("SELECT notes FROM contacts WHERE first_name='Cy'").await.unwrap(), "Age: forty", "a value that doesn't fit is kept as a note");
    let t = a.http.get(format!("{}/{id}/issues.csv", a.url)).header("x-tenant", a.tenant.to_string()).send().await.unwrap().text().await.unwrap();
    assert!(t.contains("'=cmd()") && t.lines().next().unwrap().contains("Memo") && t.contains("\n3,No,"), "{t}");
}

#[tokio::test]
async fn accounts_cannot_see_each_other() {
    let mut a = App::new().await;
    a.seed(Some("Mine"), Some("same@x.co"), None, "unknown").await;
    let (id, _, _) = a.import("other", "Email\nz@x.co\n", json!({})).await;
    let f: Uuid = sqlx::query_scalar("INSERT INTO contact_custom_fields (tenant_id,key,label,field_type) VALUES ($1,'k','Theirs','text') RETURNING id").bind(a.tenant).fetch_one(&a.pool).await.unwrap();
    a.tenant = Uuid::new_v4();
    assert_eq!(a.req("GET", &format!("/{id}"), None).await.0, 404);
    assert_eq!(a.req("GET", &format!("/{id}/issues.csv"), None).await.0, 404);
    for p in ["undo", "start", "release"] { assert_eq!(a.req("POST", &format!("/{id}/{p}"), None).await.0, 409) }
    let (_, j) = a.upload("other", "x.csv", "Email,Theirs\nsame@x.co,1\n").await;
    assert_eq!(action(&j, "Theirs")["to"], "new_custom");
    let (s, _) = a.req("PUT", &format!("/{}/mapping", j["id"].as_str().unwrap()), Some(json!({ "columns": [{ "index": 1, "action": { "to": "custom", "field_id": f } }], "settings": {} }))).await;
    assert_eq!(s, 400);
    let (_, _, r) = a.import("other", "Email\nsame@x.co\n", json!({})).await;
    assert_eq!(r["created"], 1, "another account's contact is never matched");
    assert_eq!(a.http.get(&a.url).send().await.unwrap().status(), 401);
}

#[tokio::test]
async fn reads_every_export_format() {
    let a = App::new().await;
    let csv = "Email;City\r\na@x.co;\"Or;lando\"\r\n";
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    z.start_file("export.csv", zip::write::SimpleFileOptions::default()).unwrap();
    z.write_all(csv.as_bytes()).unwrap();
    let one = z.finish().unwrap().into_inner();
    let utf16: Vec<u8> = [0xFF, 0xFE].into_iter().chain("Email\tCity\na@x.co\tOrlando\n".encode_utf16().flat_map(|u| u.to_le_bytes())).collect();
    for (n, b) in [("x.csv", csv.as_bytes().to_vec()), ("x.zip", one), ("x.csv", utf16), ("x.csv", b"\xEF\xBB\xBFEmail,City\na@x.co,\"Two\nLines\"\n".to_vec()), ("x.csv", b"Email,City\na@x.co,M\xE9xico\n".to_vec()), ("x.xlsx", include_bytes!("sample.xlsx").to_vec())] {
        let (s, j) = a.upload("other", n, b).await;
        assert_eq!(s, 200, "{j}");
        assert_eq!((action(&j, "Email")["field"].as_str(), action(&j, "City")["field"].as_str(), j["rows"].as_i64()), (Some("email"), Some("city"), Some(1)), "{j}");
    }
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    for n in ["subscribed.csv", "unsubscribed.csv"] { z.start_file(n, zip::write::SimpleFileOptions::default()).unwrap(); z.write_all(csv.as_bytes()).unwrap(); }
    for (b, want) in [(z.finish().unwrap().into_inner(), "one at a time"), (b"".to_vec(), "empty"), (b"Email\n".to_vec(), "no contacts"), (b"a@x.co,Ann\nb@x.co,Bo\n".to_vec(), "header row"), (b"%PDF-1.4".to_vec(), "CSV or XLSX"), (b"PK\x03\x04junk".to_vec(), "damaged")] {
        let (s, j) = a.upload("other", "x", b).await;
        assert!(s == 400 && j["error"].as_str().unwrap().contains(want), "{want}: {j}");
    }
}

#[tokio::test]
async fn a_restart_continues_without_doubling() {
    let a = App::new().await;
    let csv = format!("Email,Tags,Score\n{}", (0..3000).map(|i| format!("u{i}@x.co,Big List,{i}\n")).collect::<String>());
    let (_, j) = a.upload("other", "x.csv", csv).await;
    let id = j["id"].as_str().unwrap().to_string();
    let uid: Uuid = id.parse().unwrap();
    a.req("PUT", &format!("/{id}/mapping"), Some(json!({ "columns": [], "settings": {} }))).await;
    sqlx::query("UPDATE import_jobs SET status='running' WHERE id=$1").bind(uid).execute(&a.pool).await.unwrap();
    // Kill it partway, the way a server restart would.
    let p = a.pool.clone();
    let t = tokio::spawn(async move { coreswift_import::engine::run(&p, uid).await });
    loop { let n: i32 = a.one("SELECT next_row FROM import_jobs").await; if n >= 400 { break } tokio::time::sleep(std::time::Duration::from_millis(5)).await }
    t.abort();
    let _ = t.await;
    assert_eq!(a.req("GET", &format!("/{id}"), None).await.1["status"], "running");
    coreswift_import::resume(&a.pool).await.unwrap();
    coreswift_import::resume(&a.pool).await.unwrap(); // two servers waking at once
    let r = a.wait(&id).await;
    assert_eq!((r["status"].as_str(), r["created"].as_i64()), (Some("done"), Some(3000)));
    let n: (i64, i64, i64) = sqlx::query_as("SELECT (SELECT count(*) FROM contacts),(SELECT count(*) FROM contact_field_values),(SELECT count(*) FROM contact_custom_fields)").fetch_one(&a.pool).await.unwrap();
    assert_eq!(n, (3000, 3000, 1));
}
