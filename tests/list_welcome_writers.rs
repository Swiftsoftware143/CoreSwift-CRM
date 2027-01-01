//! THE WELCOME IS ONE PER CONTACT PER ACCOUNT — NEVER ONE PER LIST (kanban t_13b56431, t_be5cf737).
//!
//! History. t_c4757846 (2026-12-27) made every list writer call `lists::welcome::ensure_for_list`,
//! minting one welcome automation per LIST (measured: 480 across 9 accounts), and this test
//! enforced that call. On 2026-12-28 (t_13b56431, migration 363) the design was replaced: a
//! per-list welcome meant a person on three lists was queued three welcomes, so David's rule is
//! ONE welcome per contact per ACCOUNT. The per-list helper was deleted; a list writer now does
//! nothing at list creation (`src/lists/handlers.rs`: "NO WELCOME IS MINTED FOR A LIST").
//!
//! The old assertion kept failing on correct code, so it is re-pinned to the SHIPPED design:
//!
//!   * ONE `automation_rules` row per ACCOUNT (`trigger_config.account_welcome = true`, no list),
//!     minted ONLY by `src/lists/welcome.rs`, held to one row per account by the unique index
//!     `ux_automation_rules_account_welcome` (migration 363).
//!   * ONE welcome per (account, contact): the engine CLAIMS the `contact_welcomes` ledger row
//!     with `INSERT .. ON CONFLICT (tenant_id, contact_id) DO NOTHING` before anything is queued.
//!   * EVERY arrival path reports to the account module: contact creation (`on_contact_arrived`,
//!     from `automation/scan.rs`), list join (`on_list_joined`, from `automation/engine.rs`) and
//!     the one-minute backstop (`run_welcome_scan`, from `worker.rs`).
//!
//! This reads the source tree on disk, so a module move or an unused helper cannot defeat it.

use std::path::{Path, PathBuf};

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read_dir") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.is_dir() {
            rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn src_tree() -> (PathBuf, Vec<PathBuf>) {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rs_files(&src, &mut files);
    assert!(
        files.len() > 50,
        "source tree looks unreadable: {}",
        files.len()
    );
    (src, files)
}

fn rel(src: &Path, file: &Path) -> String {
    file.strip_prefix(src)
        .unwrap_or(file)
        .to_string_lossy()
        .to_string()
}

/// Lines a reader sees as CODE: line comments stripped (the module docs name the helpers in prose,
/// so a removed CALL must still fail here, and a comment must never satisfy a check).
fn code_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter(|l| !l.trim_start().starts_with("//"))
}

/// THE WELCOME AUTOMATION IS THE ACCOUNT-LEVEL ONE, minted only by `lists/welcome.rs`.
///
/// No other writer of `automation_rules` may carry a welcome flag: that is how the retired per-list
/// welcome (one per joined list) would come back. `welcome.rs` itself must still mint the row with
/// `account_welcome = true` on the module's own trigger label, which no generic dispatcher matches.
#[test]
fn only_the_account_welcome_module_mints_a_welcome_automation() {
    let (src, files) = src_tree();
    let mut rule_writers = Vec::new();
    let mut welcome_minters = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).expect("read rs file");
        if !code_lines(&text).any(|l| l.contains("INSERT INTO automation_rules")) {
            continue;
        }
        let r = rel(&src, file);
        rule_writers.push(r.clone());
        // A welcome FLAG on a rule: `"welcome":` or the account flag, never the ordinary word
        // (unrelated "welcome" copy and the hub welcome mail live in other files).
        let mentions_welcome =
            code_lines(&text).any(|l| l.contains("\"welcome\":") || l.contains("account_welcome"));
        if mentions_welcome {
            welcome_minters.push(r);
        }
    }
    assert!(
        rule_writers.len() >= 3,
        "expected several automation_rules writers, found {rule_writers:?}"
    );
    assert_eq!(
        welcome_minters,
        vec!["lists/welcome.rs".to_string()],
        "the welcome automation must be minted by lists/welcome.rs ALONE (one per account, kanban \
         t_13b56431); a second welcome minter is the retired per-list design coming back \
         (all automation_rules writers: {rule_writers:?})"
    );

    let welcome = std::fs::read_to_string(src.join("lists/welcome.rs")).expect("read welcome.rs");
    assert!(
        code_lines(&welcome).any(|l| l.contains("account_welcome")),
        "lists/welcome.rs no longer flags its row account_welcome — the one-per-account rule is lost"
    );
    assert!(
        welcome.contains("pub const TRIGGER_LABEL: &str = \"NewContact\""),
        "the account welcome must keep its own trigger label (NewContact) that no generic \
         per-list dispatcher matches"
    );
}

/// THE RETIRED PER-LIST HELPER STAYS GONE. No list writer — and no other Rust file — calls
/// `ensure_for_list`: if that name reappears, one welcome per list is being minted again.
#[test]
fn the_per_list_welcome_helper_stays_retired() {
    let (src, files) = src_tree();
    let mut back = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).expect("read rs file");
        if code_lines(&text).any(|l| l.contains("ensure_for_list")) {
            back.push(rel(&src, file));
        }
    }
    assert!(
        back.is_empty(),
        "per-list welcome helper is back in {back:?} — the shipped rule is ONE welcome per \
         contact per account (kanban t_13b56431), not one per list"
    );
}

/// ONE WELCOME PER CONTACT IS CLAIMED IN THE LEDGER BEFORE ANYTHING IS QUEUED, and the account
/// row is held unique by the migration that shipped the design.
#[test]
fn the_one_welcome_per_contact_ledger_claim_is_present() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let welcome = std::fs::read_to_string(src.join("lists/welcome.rs")).expect("read welcome.rs");
    let code = welcome.as_str();
    assert!(
        code.contains("INSERT INTO contact_welcomes"),
        "lists/welcome.rs no longer writes the contact_welcomes ledger"
    );
    assert!(
        code.contains("ON CONFLICT (tenant_id, contact_id) DO NOTHING"),
        "the welcome ledger claim must stay an idempotent ON CONFLICT (tenant_id, contact_id) DO \
         NOTHING — without it a second list join or a re-add sends a second welcome"
    );

    let migrations = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut found = false;
    for entry in std::fs::read_dir(&migrations).expect("read migrations") {
        let path = entry.expect("migration entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("sql") {
            continue;
        }
        if let Ok(sql) = std::fs::read_to_string(&path) {
            if sql
                .to_lowercase()
                .contains("ux_automation_rules_account_welcome")
            {
                found = true;
                break;
            }
        }
    }
    assert!(
        found,
        "no migration carries the ux_automation_rules_account_welcome unique index — the one \
         account-level welcome per account is no longer held by the schema"
    );
}

/// EVERY ARRIVAL PATH REPORTS TO THE ACCOUNT MODULE: creation, list join, and the minute backstop.
/// A path that stops reporting would leave a customer's new contact with no welcome.
#[test]
fn every_arrival_path_reports_to_the_account_welcome() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let checks = [
        (
            "automation/scan.rs",
            "welcome::on_contact_arrived(",
            "contact creation must report the arrival (on_contact_arrived)",
        ),
        (
            "automation/engine.rs",
            "welcome::on_list_joined(",
            "a list join must report the arrival (on_list_joined)",
        ),
        (
            "worker.rs",
            "welcome::run_welcome_scan(",
            "the one-minute backstop scan must keep running (run_welcome_scan)",
        ),
    ];
    for (file, needle, why) in checks {
        let text =
            std::fs::read_to_string(src.join(file)).unwrap_or_else(|e| panic!("read {file}: {e}"));
        assert!(
            code_lines(&text).any(|l| l.contains(needle)),
            "{file} no longer calls {needle}: {why}"
        );
    }
}

/// LIST WRITERS STILL EXIST AND STILL NEED NO WELCOME CALL. This keeps the tree scan honest (a
/// moved or empty source tree cannot pass) and pins the shipped rule for the list-creation code:
/// creating a list mints no welcome — the account's one welcome covers every list.
#[test]
fn list_creation_mints_no_welcome_of_its_own() {
    let (src, files) = src_tree();
    let mut writers = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).expect("read rs file");
        if !code_lines(&text).any(|l| l.contains("INSERT INTO lists")) {
            continue;
        }
        let r = rel(&src, file);
        let calls_retired = code_lines(&text).any(|l| l.contains("ensure_for_list"));
        assert!(
            !calls_retired,
            "{r} calls the retired per-list welcome helper"
        );
        writers.push(r);
    }
    assert!(
        writers.len() >= 3,
        "expected at least the create handler and the internal/tag writers, found {writers:?}"
    );
    let handler =
        std::fs::read_to_string(src.join("lists/handlers.rs")).expect("read lists/handlers.rs");
    assert!(
        code_lines(&handler).any(|l| l.contains("INSERT INTO lists")),
        "the list-creation handler no longer inserts a list row — re-point this guard"
    );
}
