# CoreSwift importer: install notes for Hermes

Adds a "Switch to CoreSwift" wizard at `/import`. Contacts only: deals, conversations and appointments are not covered.
Written without access to CoreSwift's code, so **the table names in `src/schema.rs` are assumptions**. Work on staging first.

## Install
1. Copy this folder into the workspace and add `coreswift-import = { path = "coreswift-import" }`.
   Built on axum 0.8 and sqlx 0.8. On axum 0.7, change `{id}` to `:id` in `src/api.rs`, and drop the `async fn`
   extractor in favor of `#[async_trait]`.
2. Run `migrations/0001_import_tables.sql`. It only adds three `import_*` tables and one function.
   Do NOT run `tests/coreswift_stub.sql` on a real database.
3. At startup:
   ```rust
   let problems = coreswift_import::verify(&pool).await?;
   assert!(problems.is_empty(), "importer does not match the database: {problems:#?}");
   coreswift_import::resume(&pool).await?;          // finishes imports a restart interrupted
   let app = app.merge(coreswift_import::router(pool.clone()).layer(your_login_layer));
   ```
4. The login layer must set the account from the signed-in session, never from anything the browser sends:
   `req.extensions_mut().insert(coreswift_import::Account { tenant_id, user_id });`
   Allow only users who may manage contacts, and apply CoreSwift's usual CSRF protection.
5. Edit `src/schema.rs` until `verify` returns nothing. It is the only file that knows CoreSwift's tables.
   - Column has another name: change the middle value in `FIELDS`.
   - Column does not exist: delete its line. That data then becomes a custom field by itself.
   - IDs are not UUIDs: stop and tell David. That needs changes in the import tables too.
6. Set `EMAIL_STATUS`, `SMS_STATUS` and the stored words to the ones CoreSwift's **sender** checks before a message goes out.
7. In `used_since`, add every table that shows a contact has been used (emails, texts, bookings, tickets, deals).
8. Add the wizard link to the end of signup and to the Contacts page.

## Required: keep automations quiet
The importer writes straight to the database, so app code that fires on "contact created" or "tag added" does not run.
Anything that **polls** contacts or tags, and any database trigger, must check first:
- before enrolling a contact: `SELECT NOT import_on_hold(contact_id)`
- before enrolling because of a tag: `SELECT NOT import_on_hold(contact_id, tag_id)`
- in triggers: skip when `current_setting('coreswift.importing', true) = 'on'`

The hold ends when the user presses "Allow automations". Do not backfill missed enrollments at that point.

## Prove it before going live (send David the results)
1. `DATABASE_URL=<throwaway database> cargo test` shows 10 passed.
2. On staging, `verify` returns an empty list.
3. With an automation live for new contacts and another for a tag, import a file that would match both. Zero messages go out.
4. Import a contact marked unsubscribed, then try to email and text them from CoreSwift. Both are blocked.
5. Undo removes the imported contacts and leaves the ones that were already there.
6. A second account cannot open the first account's import link.

## Good to know
- Limits: 25 MB, 200,000 rows, 40 new custom fields per file (`MAX_NEW_FIELDS`); extra columns wait for the user's choice.
- Phone numbers without a country code are read as US.
- Uploaded files are deleted when an import finishes. Unfinished uploads are cleared after 7 days, when the app restarts.
- Missed a column name from some CRM? Add it to `ALIASES` in `src/mapping.rs`.
- Rows with problems stay in `import_issues`. Include that table in account deletion.
- Try it alone: load the stub and migration into an empty database, then `cargo run --example demo`.
