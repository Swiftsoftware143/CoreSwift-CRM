//! EVERY LIST IS BORN WITH ITS WELCOME AUTOMATION (kanban t_c4757846).
//!
//! `lists::welcome::ensure_for_list` is the ONE place a list gets its welcome email + welcome text.
//! Two writers inserted a bare `lists` row and never called it, so 7 live lists carried no
//! automation at all (measured 2026-12-27: 5 x "Flawless Follow Up", 2 x "Multidirectory… Clients").
//!
//! This test reads the source tree on disk, so it cannot be defeated by a module being moved or a
//! helper becoming unused: any Rust file that INSERTs into `lists` must also name `ensure_for_list`.
//! A new list-creating door that forgets the welcome automation fails here, not months later on a
//! census of the live database.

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

#[test]
fn every_list_writer_mints_the_welcome_automation() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rs_files(&src, &mut files);
    assert!(
        files.len() > 50,
        "source tree looks unreadable: {}",
        files.len()
    );

    let mut writers = Vec::new();
    let mut missing = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).expect("read rs file");
        // The SQL that inserts a list row; `INSERT INTO list_members` must not match.
        if !text.contains("INSERT INTO lists") {
            continue;
        }
        let rel = file
            .strip_prefix(&src)
            .unwrap_or(file)
            .to_string_lossy()
            .to_string();
        writers.push(rel.clone());
        // A CALL, not the word: the module docs and this test name the helper in prose, so a
        // removed call must still fail here. Comments are stripped before looking for the call.
        let calls_it = text
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .any(|l| l.contains("ensure_for_list("));
        if !calls_it {
            missing.push(rel);
        }
    }

    assert!(
        writers.len() >= 3,
        "expected at least the create handler and the two tag writers, found {writers:?}"
    );
    assert!(
        missing.is_empty(),
        "these files INSERT a list row without calling lists::welcome::ensure_for_list, so the list \
         is born with no welcome automation: {missing:?} (all writers: {writers:?})"
    );
}
