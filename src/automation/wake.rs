//! A wake signal for the delayed-action queue.
//!
//! David, 2026-12-11: a 60-second welcome must actually arrive at 60 seconds. The queue is drained
//! by a 60-second pass, so a row queued one second after a pass would wait almost two minutes. A
//! short wait therefore arms a timer that wakes the SAME drain pass at the due instant — no second
//! evaluator, so no double send (the row is claimed by the drain).
//!
//! The timer only signals; it never runs the action itself. That keeps the async call graph acyclic
//! (an action can enqueue another delayed row) and leaves the 60-second pass as the backstop after
//! a restart.

use std::sync::OnceLock;
use std::time::Duration;

fn signal() -> &'static tokio::sync::Notify {
    static WAKE: OnceLock<tokio::sync::Notify> = OnceLock::new();
    WAKE.get_or_init(tokio::sync::Notify::new)
}

/// Ask the drain pass to look for due work now.
pub fn wake_due() {
    signal().notify_one();
}

/// Sleep until woken, or until `tick` expires — whichever is first.
pub async fn wait_for_due(tick: Duration) {
    let _ = tokio::time::timeout(tick, signal().notified()).await;
}
