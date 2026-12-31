//! The helpdesk: what a ticket is once it is meant to replace a real support desk.
//!
//! Phase 1 is deliberately narrow. It makes the queue trustworthy for email — one ticket per
//! conversation, a number a customer can quote, notes a customer can never see, and machine mail kept
//! out of the way — before any of the larger surface (knowledge base, AI answers, SLAs) is built on top.

pub mod attachments;
pub mod canned;
pub mod generate;
pub mod ingest;
pub mod junk;
pub mod kb;
pub mod learn;
pub mod merge;
pub mod notify;
pub mod reply_address;
pub mod reports;
pub mod routing;
pub mod sentiment;
pub mod sla;

pub use ingest::{ingest_inbound, IngestOutcome};
pub use sla::SlaPass;
