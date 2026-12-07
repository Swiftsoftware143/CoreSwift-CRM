//! Observability: log redaction and the shapes it refuses to let through (ARCHITECTURE.md S6).

pub mod redact;

pub use redact::{redact_line, RedactingStderr, RedactingWriter};
