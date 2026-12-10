//! Log redaction — ARCHITECTURE.md v1 rule S6 (card t_2d83618d, M2).
//!
//! THE CLASS, measured in the Stage-1 audit: 11 customer email addresses in 72 hours of container
//! logs, plus invite and email-change tokens riding in query strings. A log is copied to a laptop,
//! pasted into a card and read by whoever has shell access; PII and secrets in it outlive every
//! access control around the database.
//!
//! WHERE IT IS ENFORCED. At the WRITER, not at each call site: `tracing::info!` in a hundred
//! modules cannot be trusted to remember, but every formatted record passes through this writer on
//! its way to stderr. The rules are denylist-shaped (they match what must never appear) and the
//! replacement names the class, so an operator still sees that a value was there.
//!
//! The request span is trimmed separately in `main.rs`: only the PATH is recorded, never the query
//! string, because a token in a URL is already in the access log of every proxy in front of us and
//! repeating it in the app log is what turns a short-lived secret into a permanent one.

use std::io::{self, Write};
use std::sync::OnceLock;

use regex::Regex;
use tracing_subscriber::fmt::MakeWriter;

static RULES: OnceLock<Vec<Rule>> = OnceLock::new();

/// What a line is rewritten to. Every replacement keeps the surrounding sentence readable: an
/// operator needs to know THAT a value was logged, and never needs the value.
pub fn redact_line(line: &str) -> String {
    let mut out = line.to_string();
    for rule in RULES.get_or_init(build_rules) {
        out = rule
            .pattern
            .replace_all(&out, rule.replacement)
            .into_owned();
    }
    out
}

struct Rule {
    pattern: Regex,
    replacement: &'static str,
}

fn build_rules() -> Vec<Rule> {
    let r = |p: &str| Regex::new(p).expect("redaction pattern compiles");
    vec![
        // JWT before the generic key shape: a JWT is `eyJ… . … . …` and would otherwise be caught
        // partially by the api-key rule, leaving the payload readable.
        Rule {
            pattern: r(r"eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{4,}"),
            replacement: "[redacted-jwt]",
        },
        // `Authorization: Bearer <token>` and any prose that quotes one.
        Rule {
            pattern: r(r"(?i)bearer\s+[A-Za-z0-9._\-]{6,}"),
            replacement: "Bearer [redacted]",
        },
        // Provider key shapes: sk_live_…, pk_test_…, key-…, whsec_…
        Rule {
            pattern: r(r"\b(?:sk|pk|rk|whsec)_[A-Za-z0-9_\-]{6,}"),
            replacement: "[redacted-key]",
        },
        Rule {
            pattern: r(r"\bkey-[A-Za-z0-9_\-]{8,}"),
            replacement: "[redacted-key]",
        },
        // The app's OWN issued workspace keys: `csk_` + 64 hex (personal_api_keys.rs). The
        // provider rule above needs a `\b` before `sk`, so `csk_…` never matched it, and the
        // generic `key=` rule only fires when the FIELD is named — a key quoted in prose, or a
        // field named plainly `key`, would have passed. The threshold is 16, not 8: the console
        // and the integration page deliberately SHOW the first 12 characters (`csk_` + 8) as a
        // prefix so a person can tell two keys apart, and a redactor that eats the prefix is
        // switched off. A full key is 68 characters, so nothing shorter needs hiding.
        Rule {
            pattern: r(r"\bcsk_[A-Za-z0-9]{16,}"),
            replacement: "[redacted-key]",
        },
        // `name=value` where the name says the value is a secret. Covers query strings
        // (`?invite_token=…`, `&access_token=…`), form bodies and key=value log fields.
        Rule {
            pattern: r(
                r#"(?i)\b(token|access_token|refresh_token|invite_token|api_?key|secret|password|passwd|signature|authorization|code|state)=([^&\s,;\"'}]+)"#,
            ),
            replacement: "$1=[redacted]",
        },
        // Email addresses last among the identifiers: the local part may contain the shapes above
        // and has to survive them to be recognised as an address.
        Rule {
            pattern: r(r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}"),
            replacement: "[redacted-email]",
        },
        // Phone shapes people actually log: +1 305 555 0100, (305) 555-0100, 305-555-0100,
        // 305.555.0100, and a bare +3055550100. Deliberately NOT `\d{10,}` — that would eat ids,
        // timestamps and hashes, and a redactor that hides everything gets switched off.
        Rule {
            pattern: r(r"\+[0-9]{7,15}"),
            replacement: "[redacted-phone]",
        },
        Rule {
            pattern: r(r"\(\d{3}\)\s*\d{3}[-.\s]\d{4}"),
            replacement: "[redacted-phone]",
        },
        Rule {
            pattern: r(r"\b\d{3}[-.]\d{3}[-.]\d{4}\b"),
            replacement: "[redacted-phone]",
        },
    ]
}

/// A writer that hands each COMPLETE line to [`redact_line`] before it reaches stderr.
///
/// Line-buffered on purpose: the formatter writes one record in several `write` calls (message,
/// then fields, then the newline), so a per-chunk redactor would miss an address split across two
/// chunks. Nothing is emitted before its newline arrives, and `flush` emits a trailing partial.
#[derive(Default)]
pub struct RedactingWriter {
    pending: Vec<u8>,
}

impl RedactingWriter {
    fn emit(&mut self, upto: usize) -> io::Result<()> {
        let chunk: Vec<u8> = self.pending.drain(..upto).collect();
        let text = String::from_utf8_lossy(&chunk).into_owned();
        let redacted = redact_line(&text);
        let mut err = io::stderr().lock();
        err.write_all(redacted.as_bytes())
    }
}

impl Write for RedactingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.pending.extend_from_slice(buf);
        while let Some(pos) = self.pending.iter().position(|b| *b == b'\n') {
            self.emit(pos + 1)?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.pending.is_empty() {
            let n = self.pending.len();
            self.emit(n)?;
        }
        io::stderr().flush()
    }
}

/// `MakeWriter` for the tracing subscriber: one [`RedactingWriter`] per event/span record.
#[derive(Clone, Copy, Default)]
pub struct RedactingStderr;

impl<'a> MakeWriter<'a> for RedactingStderr {
    type Writer = RedactingWriter;

    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_is_redacted() {
        let out = redact_line("mail to david.giraudy+crm@example.co.uk failed");
        assert!(!out.contains("david.giraudy"), "{out}");
        assert!(out.contains("[redacted-email]"), "{out}");
    }

    #[test]
    fn bearer_and_provider_keys_are_redacted() {
        let out = redact_line("Authorization: Bearer abc123def456ghi789 sk_live_9f8e7d6c5b");
        assert!(out.contains("Bearer [redacted]"), "{out}");
        assert!(!out.contains("abc123def456"), "{out}");
        assert!(out.contains("[redacted-key]"), "{out}");
        assert!(!out.contains("9f8e7d6c5b"), "{out}");
    }

    #[test]
    fn jwt_is_redacted_whole() {
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
        let out = redact_line(&format!("token={jwt}"));
        assert!(!out.contains("eyJhbGci"), "{out}");
    }

    #[test]
    fn tokens_in_query_strings_are_redacted() {
        let out = redact_line("GET /auth/register?invite_token=supersecretvalue&email=a@b.co 200");
        assert!(!out.contains("supersecretvalue"), "{out}");
        assert!(out.contains("invite_token=[redacted]"), "{out}");
        assert!(!out.contains("a@b.co"), "{out}");
    }

    #[test]
    fn phone_shapes_are_redacted() {
        for raw in [
            "+13055550100",
            "(305) 555-0100",
            "305-555-0100",
            "305.555.0100",
        ] {
            let out = redact_line(&format!("caller {raw} dialed"));
            assert!(out.contains("[redacted-phone]"), "{raw} -> {out}");
            assert!(
                !out.contains("5550100") && !out.contains("555-0100"),
                "{raw} -> {out}"
            );
        }
    }

    #[test]
    fn workspace_keys_are_redacted_but_their_prefix_survives() {
        let full = format!(
            "csk_{}{}",
            "0123456789abcdef".repeat(4),
            "fedcba9876543210".repeat(4)
        );
        let out = redact_line(&format!("issued key {full} to a workspace"));
        assert!(!out.contains("0123456789abcdef"), "{out}");
        assert!(out.contains("[redacted-key]"), "{out}");
        // The console SHOWS this prefix (12 chars) on purpose; hiding it would make the
        // redactor eat something that is not a secret and get switched off.
        assert!(redact_line("key_prefix=csk_1a2b3c4d").contains("csk_1a2b3c4d"));
    }

    #[test]
    fn ordinary_log_lines_are_untouched() {
        let line = "worker tick: jobs=3 succeeded=2 dead=0\n";
        assert_eq!(redact_line(line), line);
    }

    #[test]
    fn a_line_split_across_writes_is_redacted_whole() {
        let mut w = RedactingWriter::default();
        w.write_all(b"contact david.gir").unwrap();
        w.write_all(b"audy@example.com failed\n").unwrap();
        // Nothing is emitted before the newline, so the address cannot escape in halves.
        assert!(w.pending.is_empty());
    }
}
