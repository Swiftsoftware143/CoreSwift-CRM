//! The small amount of XML a DAV server actually needs (kanban t_c335f8fa).
//!
//! Nothing here is a general XML parser: a DAV client sends a `PROPFIND`/`REPORT` body that is a
//! list of property names, and this module reads those names out of it tolerantly (any namespace
//! prefix, any casing, any whitespace). That is deliberate — a real parser is a dependency, a
//! compile cycle and a fuzz surface, and the only things we need from such a body are "which
//! properties did you ask for" and "which hrefs did you name".
//!
//! The rule that matters: a NAME that came from a caller is only ever echoed back if it is made of
//! `[A-Za-z0-9_-]` (see [`requested`]), so no caller text can become markup. Everything else that
//! reaches a response is escaped by [`escape`].

/// Escape text for XML character data or an attribute value.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// One `<d:response>` in a multistatus body.
pub struct Entry {
    pub href: String,
    /// Property elements that were found on the resource, already formed.
    pub found: Vec<String>,
    /// Local names the caller asked for that this resource does not have (answered 404, which is
    /// how a DAV client learns a property is not supported instead of waiting on it).
    pub missing: Vec<String>,
    /// An href that names nothing: the response carries a status, not a propstat.
    pub not_found: bool,
}

impl Entry {
    pub fn ok(href: String, found: Vec<String>, missing: Vec<String>) -> Self {
        Self {
            href,
            found,
            missing,
            not_found: false,
        }
    }

    pub fn missing_resource(href: String) -> Self {
        Self {
            href,
            found: Vec::new(),
            missing: Vec::new(),
            not_found: true,
        }
    }
}

/// The `207 Multi-Status` body.
pub fn multistatus(entries: &[Entry]) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <d:multistatus xmlns:d=\"DAV:\" xmlns:card=\"urn:ietf:params:xml:ns:carddav\" \
         xmlns:cal=\"urn:ietf:params:xml:ns:caldav\" xmlns:ical=\"http://apple.com/ns/ical/\" \
         xmlns:cs=\"http://calendarserver.org/ns/\">\n",
    );
    for e in entries {
        out.push_str("<d:response><d:href>");
        out.push_str(&escape(&e.href));
        out.push_str("</d:href>");
        if e.not_found {
            out.push_str("<d:status>HTTP/1.1 404 Not Found</d:status>");
        } else {
            out.push_str("<d:propstat><d:prop>");
            for p in &e.found {
                out.push_str(p);
            }
            out.push_str("</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>");
            if !e.missing.is_empty() {
                out.push_str("<d:propstat><d:prop>");
                for m in &e.missing {
                    out.push_str("<d:");
                    out.push_str(m);
                    out.push_str("/>");
                }
                out.push_str("</d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat>");
            }
        }
        out.push_str("</d:response>\n");
    }
    out.push_str("</d:multistatus>");
    out
}

/// Elements that are part of the protocol's own envelope, never a property a client wants echoed.
const STRUCTURAL: &[&str] = &[
    "prop",
    "propfind",
    "allprop",
    "propname",
    "multistatus",
    "response",
    "href",
    "status",
    "addressbook-multiget",
    "addressbook-query",
    "address-data",
    "filter",
    "prop-filter",
    "param-filter",
    "text-match",
    "vcardserver",
];

/// The property local-names a `PROPFIND` body asks for, lower-cased and sorted.
///
/// `None` means "everything": an empty body, `<allprop/>`, or a body carrying no property names —
/// the RFC's own shape for "describe the resource", so answering with the full set is correct.
pub fn requested(body: &str) -> Option<Vec<String>> {
    let bytes = body.as_bytes();
    let mut names: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let Some(gt_rel) = body[i..].find('>') else {
            break;
        };
        let gt = i + gt_rel;
        let tag = &body[i + 1..gt];
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == ':' || *c == '-' || *c == '_')
            .collect();
        if let Some(local) = name.rsplit(':').next().map(str::to_ascii_lowercase) {
            if !local.is_empty()
                && local
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                && !STRUCTURAL.contains(&local.as_str())
            {
                names.push(local);
            }
        }
        i = gt + 1;
    }
    names.sort();
    names.dedup();
    if names.is_empty() {
        None
    } else {
        Some(names)
    }
}

/// Every `<...:href>` in a `REPORT` body, in the order written, XML entities decoded.
pub fn hrefs(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let Some(gt_rel) = body[i..].find('>') else {
            break;
        };
        let gt = i + gt_rel;
        let tag = &body[i + 1..gt];
        if !tag.starts_with('/') && !tag.trim_end().ends_with('/') {
            let name: String = tag
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == ':' || *c == '-' || *c == '_')
                .collect();
            let local = name.rsplit(':').next().unwrap_or("").to_ascii_lowercase();
            if local == "href" {
                let start = gt + 1;
                if let Some(end_rel) = body[start..].find('<') {
                    out.push(unescape(body[start..start + end_rel].trim()));
                    i = start + end_rel;
                    continue;
                }
                break;
            }
        }
        i = gt + 1;
    }
    out
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requested_names_are_read_from_a_real_propfind_body() {
        let body = r#"<?xml version="1.0"?>
            <d:propfind xmlns:d="DAV:" xmlns:card="urn:ietf:params:xml:ns:carddav">
              <d:prop>
                <d:current-user-principal/>
                <card:addressbook-home-set/>
                <D:DisplayName />
              </d:prop>
            </d:propfind>"#;
        let want = requested(body).expect("names");
        assert_eq!(
            want,
            vec![
                "addressbook-home-set".to_string(),
                "current-user-principal".to_string(),
                "displayname".to_string()
            ]
        );
    }

    #[test]
    fn an_empty_propfind_means_everything() {
        assert!(requested("").is_none());
        assert!(requested("<d:propfind xmlns:d=\"DAV:\"><d:allprop/></d:propfind>").is_none());
        assert!(requested("<d:propfind xmlns:d=\"DAV:\"><d:prop/></d:propfind>").is_none());
    }

    #[test]
    fn an_empty_or_unfinished_tag_cannot_panic() {
        assert!(requested("<d:prop><d:current").is_none());
        assert!(requested("<").is_none());
        assert!(hrefs("<d:prop><d:href").is_empty());
    }

    #[test]
    fn hrefs_are_decoded_and_closing_tags_ignored() {
        let body = "<card:addressbook-multiget><d:href>/dav/addressbooks/a/contacts/1.vcf</d:href>\
                    <D:HREF>/dav/x&amp;y.vcf</D:HREF></card:addressbook-multiget>";
        assert_eq!(
            hrefs(body),
            vec![
                "/dav/addressbooks/a/contacts/1.vcf".to_string(),
                "/dav/x&y.vcf".to_string()
            ]
        );
    }

    #[test]
    fn escaping_covers_the_five_characters_that_matter() {
        assert_eq!(escape("<&>\"'"), "&lt;&amp;&gt;&quot;&apos;");
    }
}
