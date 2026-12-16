//! The private bucket that holds client documents — Cloudflare R2, spoken to directly.
//!
//! WHY THIS EXISTS (kanban t_adec685a, David 2026-11-30: files must ride Cloudflare storage
//! "that will make things lighter"). A client portal that stored documents in Postgres would bloat
//! the database, the backups and the memory; this app's container binds only its binary and
//! migrations/, so a file written at run time is gone on the next restart anyway. So the bytes live
//! in a DEDICATED, PRIVATE R2 bucket and this app keeps only a metadata row.
//!
//! Two rules this module enforces, both from the card:
//!
//!  * **the app never proxies an upload.** It signs a PUT for one exact key and the BROWSER talks to
//!    the bucket. The app writes the reservation row, then verifies what arrived (HEAD for size and
//!    type, GET for the SHA-256) and records the verified facts.
//!  * **no public URL, ever.** The bucket is private and there is no public host in this
//!    configuration. A download is a SHORT-LIVED pre-signed GET (default 300 s), so a link that
//!    leaks stops working almost immediately.
//!
//! Signature: AWS SigV4, service `s3`, region `auto` (R2's fixed region). `UNSIGNED-PAYLOAD` on the
//! pre-signed arms is required — the browser cannot compute the payload hash before it uploads — and
//! is why the app re-reads the object to hash it. Direct calls (HEAD/GET/DELETE/List) sign the real
//! payload hash of an empty body.
//!
//! Configuration comes from the environment (the compose file loads
//! `/opt/swift/secure/r2-portal-files.env`): `R2_ACCOUNT_ID`, `R2_BUCKET`, `R2_ACCESS_KEY_ID`,
//! `R2_SECRET_ACCESS_KEY`, `R2_ENDPOINT`. Absent configuration is NOT a boot error: the portal answers
//! an honest "file storage is not configured on this deployment" refusal instead of quietly writing
//! bytes somewhere they do not belong.

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

/// How long a download link lives. Short by design: a signed link is a bearer credential.
pub const DOWNLOAD_TTL_SECS: u64 = 300;
/// How long the browser has to finish an upload once it has been signed.
pub const UPLOAD_TTL_SECS: u64 = 900;

#[derive(Clone)]
pub struct R2 {
    endpoint: String,
    bucket: String,
    access_key: String,
    secret_key: String,
    http: reqwest::Client,
}

/// What a HEAD of one object reports. Only the two facts the verifier needs.
#[derive(Debug, Clone)]
pub struct HeadObject {
    pub content_type: String,
    pub size_bytes: i64,
}

/// One object in a listing.
#[derive(Debug, Clone)]
pub struct ObjectRef {
    pub key: String,
    pub size_bytes: i64,
}

fn uri_encode(raw: &str, encode_slash: bool) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b'/' if !encode_slash => out.push('/'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// A key is a `/`-separated path; each segment is escaped, the separators are kept.
fn encode_key(key: &str) -> String {
    key.split('/')
        .map(|s| uri_encode(s, true))
        .collect::<Vec<_>>()
        .join("/")
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Sort-and-encode a query into SigV4's canonical form. One definition, used by the header-signed
/// arms (List) and the pre-signed arms (PUT/GET) so the two can never disagree.
fn canonical_query(pairs: &[(String, String)]) -> String {
    let mut sorted: Vec<(String, String)> = pairs
        .iter()
        .map(|(k, v)| (uri_encode(k, true), uri_encode(v, true)))
        .collect();
    sorted.sort();
    sorted
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

impl R2 {
    /// Build the same signer for a DIFFERENT bucket from an explicit endpoint + credential pair.
    ///
    /// One SigV4 implementation for the whole app: the training library (its own private bucket, its
    /// own scoped key) uses THIS signer rather than a second copy of the canonical-request code, so
    /// the two can never drift into signing different bytes. An empty value anywhere returns `None`
    /// — a half-configured bucket is not silently acceptable.
    pub fn for_bucket(
        endpoint: &str,
        bucket: &str,
        access_key: &str,
        secret_key: &str,
    ) -> Option<Self> {
        if endpoint.trim().is_empty()
            || bucket.trim().is_empty()
            || access_key.trim().is_empty()
            || secret_key.trim().is_empty()
        {
            return None;
        }
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .ok()?;
        Some(Self {
            endpoint: endpoint.trim_end_matches('/').to_string(),
            bucket: bucket.trim().to_string(),
            access_key: access_key.trim().to_string(),
            secret_key: secret_key.trim().to_string(),
            http,
        })
    }

    /// Read the configuration from the environment. `None` = this deployment has no bucket wired.
    pub fn from_env() -> Option<Self> {
        let get = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let endpoint = get("R2_ENDPOINT")?;
        let bucket = get("R2_BUCKET")?;
        let access_key = get("R2_ACCESS_KEY_ID")?;
        let secret_key = get("R2_SECRET_ACCESS_KEY")?;
        Self::for_bucket(&endpoint, &bucket, &access_key, &secret_key)
    }

    pub fn bucket(&self) -> &str {
        &self.bucket
    }

    fn host(&self) -> String {
        self.endpoint
            .split("//")
            .nth(1)
            .unwrap_or(&self.endpoint)
            .trim_end_matches('/')
            .to_string()
    }

    fn object_path(&self, key: &str) -> String {
        format!("/{}/{}", encode_key(&self.bucket), encode_key(key))
    }

    /// The signing key chain for one day.
    fn signing_key(&self, day: &str) -> Vec<u8> {
        let mut k = HmacSha256::new_from_slice(format!("AWS4{}", self.secret_key).as_bytes())
            .expect("hmac accepts any key length");
        k.update(day.as_bytes());
        let k_date = k.finalize().into_bytes();
        let mut k = HmacSha256::new_from_slice(&k_date).expect("hmac accepts any key length");
        k.update(b"auto");
        let k_region = k.finalize().into_bytes();
        let mut k = HmacSha256::new_from_slice(&k_region).expect("hmac accepts any key length");
        k.update(b"s3");
        let k_service = k.finalize().into_bytes();
        let mut k = HmacSha256::new_from_slice(&k_service).expect("hmac accepts any key length");
        k.update(b"aws4_request");
        k.finalize().into_bytes().as_slice().to_vec()
    }

    /// Header-signed request (the arms the app itself makes: HEAD, GET, DELETE, List).
    /// Returns the URL plus the headers to send; the body is empty for those verbs.
    fn signed_request(
        &self,
        method: &str,
        path: &str,
        query: &[(String, String)],
    ) -> (String, reqwest::header::HeaderMap) {
        self.signed_request_with_body(method, path, query, b"", None)
    }

    /// The same signer with a REAL payload hash and an optional signed `content-type` header —
    /// used by `put` (the media library's upload). The bucket verifies the exact bytes.
    fn signed_request_with_body(
        &self,
        method: &str,
        path: &str,
        query: &[(String, String)],
        body: &[u8],
        content_type: Option<&str>,
    ) -> (String, reqwest::header::HeaderMap) {
        let host = self.host();
        let now = chrono::Utc::now();
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let day = now.format("%Y%m%d").to_string();
        let payload_hash = sha256_hex(body);
        let (canonical_headers, signed) = match content_type {
            Some(ct) => (
                format!(
                    "content-type:{ct}\nhost:{host}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n"
                ),
                "content-type;host;x-amz-content-sha256;x-amz-date",
            ),
            None => (
                format!("host:{host}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n"),
                "host;x-amz-content-sha256;x-amz-date",
            ),
        };
        let canonical_request = format!(
            "{method}\n{path}\n{}\n{canonical_headers}\n{signed}\n{payload_hash}",
            canonical_query(query)
        );
        let scope = format!("{day}/auto/s3/aws4_request");
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            sha256_hex(canonical_request.as_bytes())
        );
        let k_signing = self.signing_key(&day);
        let mut k = HmacSha256::new_from_slice(&k_signing).expect("hmac accepts any key length");
        k.update(string_to_sign.as_bytes());
        let signature = hex::encode(k.finalize().into_bytes());

        let mut headers = reqwest::header::HeaderMap::new();
        let auth = format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={signature}",
            self.access_key
        );
        headers.insert(
            reqwest::header::AUTHORIZATION,
            reqwest::header::HeaderValue::from_str(&auth).expect("ascii header"),
        );
        headers.insert(
            "x-amz-content-sha256",
            reqwest::header::HeaderValue::from_str(&payload_hash).expect("hex header"),
        );
        headers.insert(
            "x-amz-date",
            reqwest::header::HeaderValue::from_str(&amz_date).expect("date header"),
        );
        headers.insert(
            reqwest::header::HOST,
            reqwest::header::HeaderValue::from_str(&host).expect("host header"),
        );
        if let Some(ct) = content_type {
            headers.insert(
                reqwest::header::CONTENT_TYPE,
                reqwest::header::HeaderValue::from_str(ct).expect("ascii content type"),
            );
        }

        let mut url = format!("{}{}", self.endpoint, path);
        if !query.is_empty() {
            url.push('?');
            url.push_str(&canonical_query(query));
        }
        (url, headers)
    }

    /// A pre-signed URL: the browser uses it directly, so the app never touches the bytes.
    ///
    /// Only the `host` header is signed. The caller cannot smuggle a different object into the
    /// signature (the key is in the path), but it CAN send any Content-Type — which is why
    /// [`super::files`] verifies the stored type and size with [`Self::head`] before a file is
    /// accepted, and deletes the object when they disagree.
    pub fn presign(&self, method: &str, key: &str, expires_secs: u64) -> String {
        let host = self.host();
        let path = self.object_path(key);
        let now = chrono::Utc::now();
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let day = now.format("%Y%m%d").to_string();
        let scope = format!("{day}/auto/s3/aws4_request");
        let credential = format!("{}/{scope}", self.access_key);
        let mut query: Vec<(String, String)> = vec![
            ("X-Amz-Algorithm".into(), "AWS4-HMAC-SHA256".into()),
            ("X-Amz-Credential".into(), credential),
            ("X-Amz-Date".into(), amz_date.clone()),
            ("X-Amz-Expires".into(), expires_secs.to_string()),
            ("X-Amz-SignedHeaders".into(), "host".into()),
        ];
        let canonical_headers = format!("host:{host}\n");
        let canonical_request = format!(
            "{method}\n{path}\n{}\n{canonical_headers}\nhost\nUNSIGNED-PAYLOAD",
            canonical_query(&query)
        );
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            sha256_hex(canonical_request.as_bytes())
        );
        let k_signing = self.signing_key(&day);
        let mut k = HmacSha256::new_from_slice(&k_signing).expect("hmac accepts any key length");
        k.update(string_to_sign.as_bytes());
        let signature = hex::encode(k.finalize().into_bytes());
        query.push(("X-Amz-Signature".into(), signature));
        format!("{}{}?{}", self.endpoint, path, canonical_query(&query))
    }

    pub fn presign_get(&self, key: &str) -> String {
        self.presign("GET", key, DOWNLOAD_TTL_SECS)
    }

    pub fn presign_put(&self, key: &str) -> String {
        self.presign("PUT", key, UPLOAD_TTL_SECS)
    }

    /// Write one object into the bucket (the media library stores the bytes here, never in the
    /// database and never on local disk). The body hash is signed, so the bucket verifies the bytes.
    pub async fn put(&self, key: &str, bytes: &[u8], content_type: &str) -> Result<(), String> {
        let (url, headers) = self.signed_request_with_body(
            "PUT",
            &self.object_path(key),
            &[],
            bytes,
            Some(content_type),
        );
        let resp = self
            .http
            .put(url)
            .headers(headers)
            .body(bytes.to_vec())
            .send()
            .await
            .map_err(|e| format!("bucket unreachable: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("bucket answered {}", resp.status()));
        }
        Ok(())
    }

    /// What the bucket actually holds for one key.
    pub async fn head(&self, key: &str) -> Result<HeadObject, String> {
        let (url, headers) = self.signed_request("HEAD", &self.object_path(key), &[]);
        let resp = self
            .http
            .head(url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| format!("bucket unreachable: {e}"))?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Err("not_found".to_string());
        }
        if !resp.status().is_success() {
            return Err(format!("bucket answered {}", resp.status()));
        }
        let size_bytes = resp
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(-1);
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_string();
        Ok(HeadObject {
            content_type,
            size_bytes,
        })
    }

    /// Read one object back — used to compute the SHA-256 the metadata row stores, so the hash is a
    /// fact about the BYTES IN THE BUCKET rather than something the browser told us.
    pub async fn get(&self, key: &str) -> Result<Vec<u8>, String> {
        let (url, headers) = self.signed_request("GET", &self.object_path(key), &[]);
        let resp = self
            .http
            .get(url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| format!("bucket unreachable: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("bucket answered {}", resp.status()));
        }
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| format!("could not read the object: {e}"))
    }

    pub async fn delete(&self, key: &str) -> Result<(), String> {
        let (url, headers) = self.signed_request("DELETE", &self.object_path(key), &[]);
        let resp = self
            .http
            .delete(url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| format!("bucket unreachable: {e}"))?;
        // S3 answers 204 for a delete whether or not the object existed; 404 is also fine here.
        if resp.status().is_success() || resp.status() == reqwest::StatusCode::NOT_FOUND {
            Ok(())
        } else {
            Err(format!("bucket answered {}", resp.status()))
        }
    }

    /// Every object under one prefix (paged). `ListObjectsV2`, hand-parsed: the bucket has a small
    /// flat shape (`tenants/<id>/<random>/<name>`) and one page is 1000 keys, so a tenant prefix is
    /// walked in a handful of round trips at worst.
    pub async fn list_prefix(&self, prefix: &str) -> Result<Vec<ObjectRef>, String> {
        let mut out: Vec<ObjectRef> = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut query: Vec<(String, String)> = vec![
                ("list-type".into(), "2".into()),
                ("prefix".into(), prefix.to_string()),
                ("max-keys".into(), "1000".into()),
            ];
            if let Some(t) = &token {
                query.push(("continuation-token".into(), t.clone()));
            }
            let (url, headers) =
                self.signed_request("GET", &format!("/{}", encode_key(&self.bucket)), &query);
            let resp = self
                .http
                .get(url)
                .headers(headers)
                .send()
                .await
                .map_err(|e| format!("bucket unreachable: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("bucket answered {} for a listing", resp.status()));
            }
            let body = resp
                .text()
                .await
                .map_err(|e| format!("could not read the listing: {e}"))?;
            let mut rest = body.as_str();
            while let Some(start) = rest.find("<Contents>") {
                let after = &rest[start + "<Contents>".len()..];
                let Some(end) = after.find("</Contents>") else {
                    break;
                };
                let block = &after[..end];
                let key = tag_value(block, "Key");
                let size = tag_value(block, "Size")
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(0);
                if let Some(key) = key {
                    out.push(ObjectRef {
                        key,
                        size_bytes: size,
                    });
                }
                rest = &after[end + "</Contents>".len()..];
            }
            let next = tag_value(&body, "NextContinuationToken");
            let truncated = tag_value(&body, "IsTruncated")
                .map(|v| v.eq_ignore_ascii_case("true"))
                .unwrap_or(false);
            if !truncated || next.is_none() {
                break;
            }
            token = next;
        }
        Ok(out)
    }

    /// Delete every object under a prefix. Returns how many objects were removed.
    ///
    /// This is the ERASURE arm: "the data is gone" must be true of the bucket too, not only of the
    /// rows. A failure is returned, never swallowed — an erasure that could not reach the bucket has
    /// not happened.
    pub async fn purge_prefix(&self, prefix: &str) -> Result<usize, String> {
        let objects = self.list_prefix(prefix).await?;
        let mut removed = 0usize;
        for object in objects {
            self.delete(&object.key).await?;
            removed += 1;
        }
        Ok(removed)
    }
}

/// The text between `<tag>` and `</tag>`, if present. The listing XML is flat and machine-generated,
/// so a hand parse is honest here and avoids a second XML dependency for one call shape.
fn tag_value(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> R2 {
        R2 {
            endpoint: "https://acct123.r2.cloudflarestorage.com".into(),
            bucket: "sws-portal-files".into(),
            access_key: "AKIAEXAMPLE".into(),
            secret_key: "secret".into(),
            http: reqwest::Client::new(),
        }
    }

    /// A pre-signed URL must carry the five SigV4 query parameters and a lowercase hex signature, and
    /// must point at the exact object key inside THIS bucket — the only object the signature covers.
    #[test]
    fn presign_carries_the_sigv4_shape_and_the_exact_key() {
        let r2 = fixture();
        let url = r2.presign_get("tenants/abc/xyz/report.pdf");
        for needle in [
            "/sws-portal-files/tenants/abc/xyz/report.pdf?",
            "X-Amz-Algorithm=AWS4-HMAC-SHA256",
            "X-Amz-Credential=AKIAEXAMPLE%2F",
            "X-Amz-Expires=300",
            "X-Amz-SignedHeaders=host",
            "X-Amz-Signature=",
        ] {
            assert!(url.contains(needle), "{needle} missing from {url}");
        }
        let sig = url
            .split("X-Amz-Signature=")
            .nth(1)
            .unwrap()
            .split('&')
            .next()
            .unwrap();
        assert_eq!(sig.len(), 64, "signature must be 32 bytes of hex");
        assert!(sig
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }

    /// A space or an accent in a filename must never be able to change the path the signature covers.
    #[test]
    fn object_keys_are_encoded_per_segment() {
        let r2 = fixture();
        let path = r2.object_path("tenants/a b/c d/My File (1).pdf");
        assert_eq!(
            path,
            "/sws-portal-files/tenants/a%20b/c%20d/My%20File%20%281%29.pdf"
        );
        assert_eq!(
            encode_key("a/b"),
            "a/b",
            "the separators are structure, not data"
        );
    }

    #[test]
    fn query_is_sorted_and_encoded() {
        let q = canonical_query(&[("b".into(), "2".into()), ("a".into(), "x y".into())]);
        assert_eq!(q, "a=x%20y&b=2");
    }

    #[test]
    fn xml_tags_are_read_without_a_parser() {
        let body = "<ListBucketResult><IsTruncated>false</IsTruncated>\
                    <Contents><Key>tenants/a/x.pdf</Key><Size>12</Size></Contents></ListBucketResult>";
        assert_eq!(tag_value(body, "Key").as_deref(), Some("tenants/a/x.pdf"));
        assert_eq!(tag_value(body, "Size").as_deref(), Some("12"));
        assert_eq!(tag_value(body, "IsTruncated").as_deref(), Some("false"));
        assert!(tag_value(body, "NextContinuationToken").is_none());
    }
}
