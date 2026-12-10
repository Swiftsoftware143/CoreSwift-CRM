//! Compile-time provenance for /api/health.
//!
//! The deploy script's attempt to stage a BUILD_INFO file into the image never reached the running
//! container (the active build path does not run that section), so `commit:"unknown"` was the honest
//! answer for several deploys. The SOURCE TREE always has the information: cargo compiles this app from
//! the repo, which is a git checkout. Reading it here embeds the commit in the BINARY itself, so the
//! answer travels with the artifact no matter which path builds or ships it.
//!
//! Never guesses: with no git available it emits "unknown", so a deploy can never look verified while
//! saying nothing.
//!
//! FRESHNESS (kanban t_0f1a687a): the rerun watch must name the ref THIS checkout points at.
//! Watching only `.git/HEAD` + `.git/refs/heads/main` missed every commit made on a side branch —
//! HEAD keeps the same `ref: refs/heads/<branch>` bytes and `refs/heads/main` does not move — so
//! cargo reused this script's stale output and the binary reported the PREVIOUS commit.
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// Where git actually keeps a file: `.git` is a FILE in a worktree or a submodule, so the literal
/// `.git/<name>` path would watch nothing there. `--git-path` resolves the real location.
fn git_path(name: &str) -> Option<String> {
    git(&["rev-parse", "--git-path", name])
}

fn main() {
    // Watch the resolved symbolic ref (refs/heads/<branch>) in addition to HEAD. A commit on a
    // branch rewrites the loose ref file, which is the only file that moves for a side branch.
    let mut watched: Vec<String> =
        vec![".git/HEAD".to_string(), ".git/refs/heads/main".to_string()];
    if let Some(head) = git_path("HEAD") {
        watched.push(head);
    }
    if let Some(branch_ref) = git(&["symbolic-ref", "-q", "HEAD"]) {
        let loose = git_path(&branch_ref).unwrap_or_else(|| format!(".git/{branch_ref}"));
        // A PACKED ref has no loose file: its value lives in `.git/packed-refs`, which moves on
        // `git pack-refs`/`git gc` even though no branch file changes.
        if !std::path::Path::new(&loose).exists() {
            if let Some(packed) = git_path("packed-refs") {
                watched.push(packed);
            }
        }
        watched.push(loose);
    }
    watched.sort();
    watched.dedup();
    for path in watched {
        println!("cargo:rerun-if-changed={path}");
    }
    // A rollback must be visible, so a dirty tree is stated rather than smoothed over.
    let commit = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".to_string());
    let dirty = git(&["status", "--porcelain"])
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    let stamp = git(&["log", "-1", "--format=%cI"]).unwrap_or_else(|| "unknown".to_string());
    println!(
        "cargo:rustc-env=BUILD_COMMIT={}{}",
        commit,
        if dirty { "-dirty" } else { "" }
    );
    println!("cargo:rustc-env=BUILD_TIME={stamp}");
    // The 40-char sha and the branch name, additionally to the short sha. A 7-character literal is
    // small enough for rustc to materialise as an immediate operand inside .text, so `strings`/
    // `grep` on the artifact cannot find it and a deploy check that greps the binary reports "the
    // commit is not in the running binary" for a binary that demonstrably serves it (measured
    // 2026-12-09, card t_5507f713). The full sha cannot be encoded as an immediate, so it lives in
    // .rodata and survives any byte-level provenance check.
    let commit_full = git(&["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".to_string());
    let git_ref =
        git(&["symbolic-ref", "--short", "-q", "HEAD"]).unwrap_or_else(|| "detached".to_string());
    println!("cargo:rustc-env=BUILD_COMMIT_FULL={commit_full}");
    println!("cargo:rustc-env=BUILD_REF={git_ref}");
}
