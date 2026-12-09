//! The workspace ADDRESS (`tenants.slug`) — the one predicate every door that mints or renames a
//! workspace binds through.
//!
//! `tenants.slug` is not a label: it is the leftmost DNS label of the workspace's own host
//! (`<slug>.coreswiftcrm.com`, resolved by `calendar_host::mod` from the `Host` header, and matched
//! by nginx's regex `^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.coreswiftcrm\.com$`). Until this
//! module existed, every writer bound the caller's string VERBATIM:
//!
//! * `POST /api/auth/register { "account_slug": "Acme_Plumbing" }` stored a slug the edge cannot
//!   route — the workspace was created, the customer was shown
//!   `Acme_Plumbing.coreswiftcrm.com`, and that address never resolved. Same for a dot, a space, a
//!   non-ASCII character or a 64-character name.
//! * `POST /api/auth/register { "account_slug": "www" }` (or `app`, `admin`, `booking`, `inbox`)
//!   stored an address that is ALREADY one of this deployment's own hosts: the customer's booking
//!   link pointed at CoreSwift's marketing page, and a platform host the operator later adds would
//!   collide with a customer's workspace.
//!
//! So one normaliser and one reserved list, applied before the write, and the caller binds what
//! these return — never the raw field. Normalising (rather than refusing) a merely messy value is
//! deliberate: the sign-up form already slugifies what the owner types, so `"Acme Plumbing"` and
//! `"acme-plumbing"` must land on the same address, and an API caller that sends capitals gets the
//! address the form would have produced instead of a lecture. RESERVED names ARE refused with a
//! sentence, because silently handing a customer `app-2` for `app` would be a worse address than a
//! clear answer.

/// The form (`www-app/coreswift/login.html::slugifyWs`) truncates a typed workspace name here, and
/// the nginx label limit is 63; keeping both doors on the same 40 leaves room for a suffix when a
/// taken address is retried (`acme-plumbing-3f2a`) without exceeding either.
pub const MAX_ADDRESS_CHARS: usize = 40;

/// Labels that are CoreSwift's own hosts (or that the operator must be free to add) and can
/// therefore never name a customer workspace. Read from this deployment's vhosts
/// (`/opt/swift/nginx/sites/*coreswift*`: `www`, `app`, `admin`, `booking`, `inbox`, `pmail`) plus
/// the names a mail/DNS/status surface would need — adding one here costs a customer nothing,
/// while discovering the collision later costs them their address.
pub const RESERVED: &[&str] = &[
    "www",
    "app",
    "admin",
    "api",
    "mail",
    "inbox",
    "pmail",
    "smtp",
    "imap",
    "pop",
    "ns1",
    "ns2",
    "status",
    "booking",
    "docs",
    "help",
    "support",
    "portal",
    "login",
    "signup",
    "register",
    "cdn",
    "static",
    "assets",
    "calendar",
    "crm",
    "mcp",
    "dev",
    "staging",
    "autodiscover",
    "autoconfig",
    "localhost",
];

/// Trim, lower-case and reduce to the address grammar `[a-z0-9]+(-[a-z0-9]+)*`, capped at
/// [`MAX_ADDRESS_CHARS`]. Returns `None` when nothing usable remains (so a caller can fall back to
/// its own derivation instead of minting an empty address).
pub fn normalise(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut last_was_dash = true; // true also suppresses a LEADING dash
    for ch in raw.trim().chars() {
        let c = ch.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
            last_was_dash = false;
        } else if !last_was_dash {
            out.push('-');
            last_was_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.len() > MAX_ADDRESS_CHARS {
        out.truncate(MAX_ADDRESS_CHARS);
        while out.ends_with('-') {
            out.pop();
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// The customer-facing reason a (already normalised) address cannot be used, if any.
pub fn refusal(slug: &str) -> Option<String> {
    if RESERVED.contains(&slug) {
        return Some(format!(
            "'{slug}' is a CoreSwift address, so it cannot be used for a workspace. Choose another \
             one — your booking page and calendar links use this address."
        ));
    }
    None
}

/// Normalise AND check in one step: the value to persist, or the sentence to answer the caller.
pub fn checked(raw: &str) -> Result<String, String> {
    let slug = normalise(raw).ok_or_else(|| {
        "That address has no letters or numbers in it. Use letters, numbers and hyphens, for \
         example 'acme-plumbing'."
            .to_string()
    })?;
    match refusal(&slug) {
        Some(sentence) => Err(sentence),
        None => Ok(slug),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_name_lowers_and_hyphenates_exactly_as_the_form_does() {
        // The form's own slugifyWs produces this, so the two doors must agree.
        assert_eq!(
            normalise("Acme Plumbing"),
            Some("acme-plumbing".to_string())
        );
        assert_eq!(
            normalise("  ACME   Plumbing!! "),
            Some("acme-plumbing".to_string())
        );
        assert_eq!(normalise("bob's bikes"), Some("bob-s-bikes".to_string()));
    }

    #[test]
    fn an_address_the_edge_cannot_route_is_never_stored() {
        // nginx matches ^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$ — every one of these was stored
        // verbatim before this module and produced a host that did not resolve.
        for raw in [
            "Acme_Plumbing",
            "acme.plumbing",
            "acme plumbing",
            "Ünïcode Co",
        ] {
            let slug = normalise(raw).expect("something usable remains");
            assert!(
                slug.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
                "{raw} -> {slug} still carries a character the edge refuses"
            );
            assert!(
                !slug.starts_with('-') && !slug.ends_with('-'),
                "{raw} -> {slug}"
            );
        }
    }

    #[test]
    fn a_reserved_host_is_refused_with_a_sentence() {
        for raw in ["www", "APP", "Admin", "booking", "inbox", "api", "mail"] {
            let err =
                checked(raw).expect_err("a platform host must not become a workspace address");
            assert!(err.contains("Choose another"), "{raw}: {err}");
        }
    }

    #[test]
    fn an_ordinary_name_still_passes() {
        assert_eq!(checked("Acme Plumbing").as_deref(), Ok("acme-plumbing"));
        assert_eq!(checked("probe-1209").as_deref(), Ok("probe-1209"));
    }

    #[test]
    fn a_value_with_nothing_usable_is_refused_in_words() {
        let err = checked("   - !!! ").expect_err("no letters or digits");
        assert!(err.contains("letters, numbers and hyphens"), "{err}");
    }

    #[test]
    fn the_cap_keeps_the_address_inside_both_limits() {
        let long = "a".repeat(80);
        let slug = normalise(&long).unwrap();
        assert_eq!(slug.len(), MAX_ADDRESS_CHARS);
        assert!(slug.len() <= 63, "the nginx label limit");
    }
}
