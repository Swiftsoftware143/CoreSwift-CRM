//! ONE source vocabulary for every lead-capturing door (kanban t_7da77ddf, David 2026-12-08).
//!
//! Before this file, each door wrote its own idea of "where did this person come from":
//! `contacts.source` held `inbound_email`, `funnel:<slug>`, `funnelswift:funnelswift`, `booking`,
//! `deal`, … — free text, no list could be built on it, and most doors left it NULL. The owner
//! asked for one thing: a lead carries WHERE it came from (Facebook page, Google, a QR code, a
//! web-to-lead form, an import), as a normalised value AND a tag the product can list by.
//!
//! # The rules
//! * **One closed vocabulary.** [`label`] maps a caller's spelling (any case, punctuation, the
//!   common aliases — `fb`, `facebook page`, `meta`, `google adwords`, `qr code`, `csv`, …) to one
//!   canonical label. Anything unrecognised is `Other` (and the raw value is kept by the caller
//!   where it has somewhere to put it) — never stored as free text in a second spelling.
//! * **The tag is `Source: <Label>`; the column is the bare label.** `contacts.source` stores the
//!   vocabulary value (`Inbound Email`), the tag stores the same value spelled as a tag
//!   (`Source: Inbound Email`). Any reader that receives a stored column value accepts both
//!   spellings via [`label`] / [`stored_channel`]. Applied to the contact in the contact's OWN
//!   workspace, so a
//!   lead SwiftSoftware captures on a client's behalf lands, tagged, in THAT tenant — it is never
//!   written into the admin workspace and copied.
//! * **The column is first-touch.** A later touch does not overwrite who found the person first,
//!   but the source TAG is still applied (a person can arrive twice through two channels; the list
//!   of "who came from Facebook" must not lose them).
//! * **A captured lead is a Prospect.** [`record_lead_capture`] also applies the `Prospect`
//!   lifecycle tag unless the card already carries `Customer` / `<Product> Customer`, which is what
//!   makes the "All Prospects" list (rule: tag `Prospect`) fill itself on capture.

use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::errors::AppError;

/// The prefix every source tag carries. One spelling, used by the lists and the backfill.
pub const TAG_PREFIX: &str = "Source: ";

/// The closed vocabulary, in the order the console should offer it.
pub const LABELS: [&str; 16] = [
    "Facebook",
    "Instagram",
    "Google",
    "LinkedIn",
    "TikTok",
    "YouTube",
    "QR",
    "Web-to-Lead",
    "Import",
    "Inbound Email",
    "Booking",
    "Purchase",
    "Referral",
    "Manual",
    "API",
    "Other",
];

/// The comparison key for a spelling: lowercase, `Source: ` prefix dropped, punctuation collapsed
/// to single spaces — so `"web-to-lead"`, `"web_to_lead"` and `"Source: Web-to-Lead"` all reach
/// the same table as `"web to lead"`.
fn key_of(raw: &str) -> String {
    let lower = raw.trim().to_lowercase();
    let stripped = lower
        .strip_prefix("source:")
        .unwrap_or(&lower)
        .trim()
        .to_lowercase();
    let collapsed = stripped
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>();
    collapsed.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One canonical label for a caller's spelling, or `None` for an empty value.
///
/// Matching is case-insensitive and ignores punctuation/whitespace, so `"Facebook page"`,
/// `"facebook_page"` and `" Facebook "` are the same source. Any value that already carries the
/// `Source: ` prefix is read through the same table (so re-processing a tag name is idempotent).
pub fn label(raw: &str) -> Option<&'static str> {
    if raw.trim().is_empty() {
        return None;
    }
    let key = key_of(raw);

    // A value that starts with a fleet app's slug is a lead that app captured (`funnelswift`,
    // `incentiveswift:iqs_submission`, `xride-dispatch`, …). Which app stays in
    // `metadata.source_app`; the CHANNEL is the web.
    for app in [
        "funnelswift",
        "incentiveswift",
        "adaswift",
        "workflowswift",
        "missedcallrespondr",
        "missedcall",
        "multidirectory",
        "xride",
    ] {
        if key.starts_with(app) {
            return Some("Web-to-Lead");
        }
    }

    Some(match key.as_str() {
        "facebook" | "fb" | "meta" | "facebook page" | "facebook ad" | "facebook ads"
        | "fb page" => "Facebook",
        "instagram" | "ig" | "insta" | "instagram page" => "Instagram",
        "google" | "google ads" | "adwords" | "google adwords" | "google search" | "seo" => {
            "Google"
        }
        "linkedin" | "li" => "LinkedIn",
        "tiktok" | "tik tok" => "TikTok",
        "youtube" | "yt" => "YouTube",
        "qr" | "q r" | "qr code" | "scan" | "scanned qr" => "QR",
        "web" | "web to lead" | "webtolead" | "website" | "website form" | "form"
        | "landing page" | "web form" | "prequal" => "Web-to-Lead",
        "import" | "csv" | "upload" | "csv import" | "spreadsheet" => "Import",
        "inbound email" | "inbound" | "email" | "inbox" | "mail" => "Inbound Email",
        "booking" | "appointment" | "booking page" | "calendar" => "Booking",
        "purchase" | "checkout" | "stripe" | "payment" | "paid" => "Purchase",
        "referral" | "referral partner" | "partner" | "word of mouth" => "Referral",
        "manual" | "console" | "typed" | "added by hand" | "owner" => "Manual",
        "api" | "spoke" | "external api" | "integration" => "API",
        // The app-attribution slugs a spoke or an internal writer used to store in this column.
        // They all describe a lead captured by a web product → Web-to-Lead; which app did it stays
        // in `metadata.source_app`.
        "funnelswift"
        | "funnelswift funnel"
        | "incentiveswift"
        | "incentiveswift iqs submission"
        | "adaswift"
        | "adaswift signup"
        | "workflowswift"
        | "missedcallrespondr"
        | "missedcall responder"
        | "missedcall"
        | "multidirectory"
        | "multi directory"
        | "xride dispatch"
        | "xride"
        | "funnel swift mobile" => "Web-to-Lead",
        _ => "Other",
    })
}

/// The tag name for a raw source: `Source: Facebook`.
pub fn tag_name(raw: &str) -> Option<String> {
    label(raw).map(|l| format!("{TAG_PREFIX}{l}"))
}

/// The closed-vocabulary channel a STORED `contacts.source` value already is, or `None` when the
/// value is not one of [`LABELS`] (a legacy capture-app slug, a spoke slug, free text).
///
/// Both spellings read as the channel: the bare label the writers store now (`Inbound Email`) and
/// the tag spelling older rows carry (`Source: Inbound Email`, which migration 269 wrote). The
/// Integration Center uses this to tell "this lead came in through one of CoreSwift's OWN channels"
/// from "a capture app pushed it" — a channel is not a capture app, so it must never surface as an
/// "Unrecognized source" (kanban t_6c5be527).
pub fn stored_channel(raw: &str) -> Option<&'static str> {
    let key = key_of(raw);
    if key.is_empty() {
        return None;
    }
    LABELS.iter().copied().find(|l| key_of(l) == key)
}

/// Get-or-create a tag category of this tenant, returning its id.
async fn ensure_category(db: &PgPool, tenant_id: Uuid, name: &str) -> Result<Uuid, AppError> {
    if let Some(id) = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM tag_categories WHERE tenant_id = $1 AND lower(name) = lower($2) LIMIT 1",
    )
    .bind(tenant_id)
    .bind(name)
    .fetch_optional(db)
    .await?
    {
        return Ok(id);
    }
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO tag_categories (id, tenant_id, name, color) VALUES ($1, $2, $3, '#0891B2') \
         ON CONFLICT (tenant_id, name) DO NOTHING",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(name)
    .execute(db)
    .await?;
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM tag_categories WHERE tenant_id = $1 AND name = $2 LIMIT 1",
    )
    .bind(tenant_id)
    .bind(name)
    .fetch_one(db)
    .await
    .map_err(AppError::from)
}

/// Get-or-create a tag by name inside one tenant, attached to `category`.
///
/// The category is created when absent, so the first Facebook lead in a brand-new workspace can
/// still be tagged (a capture is never refused because the vocabulary rows are missing).
pub async fn ensure_tag(
    db: &PgPool,
    tenant_id: Uuid,
    name: &str,
    category: &str,
    color: &str,
) -> Result<Uuid, AppError> {
    let name = crate::security::tag_name::normalize_or_validation(name)?;
    // The same normalisation-key lookup every other by-name door uses (`takes-surveys` ==
    // `Takes Surveys`): a link-type default tag and a pushed campaign-name tag spelling the same
    // word differently must land on ONE row (kanban t_90910371).
    if let Some(id) = crate::tags::find_by_name_key(db, tenant_id, &name)
        .await
        .map_err(AppError::from)?
    {
        return Ok(id);
    }
    let category_id = ensure_category(db, tenant_id, category).await?;
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO tags (id, tenant_id, name, color, category_id) VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (tenant_id, name) DO NOTHING",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(&name)
    .bind(color)
    .bind(category_id)
    .execute(db)
    .await?;
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM tags WHERE tenant_id = $1 AND name = $2 LIMIT 1")
        .bind(tenant_id)
        .bind(&name)
        .fetch_one(db)
        .await
        .map_err(AppError::from)
}

/// Apply a tag with the module's fan-out (`TagAdded` + dynamic lists) when the assignment is new.
pub async fn apply_tag(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    tag_id: Uuid,
) -> Result<bool, AppError> {
    let inserted = sqlx::query(
        "INSERT INTO tag_assignments (id, tag_id, entity_type, entity_id, tenant_id) \
         VALUES ($1, $2, 'contact', $3, $4) \
         ON CONFLICT (tag_id, entity_type, entity_id, tenant_id) DO NOTHING",
    )
    .bind(Uuid::new_v4())
    .bind(tag_id)
    .bind(contact_id)
    .bind(tenant_id)
    .execute(db)
    .await?;
    let applied = inserted.rows_affected() == 1;
    if applied {
        crate::automation::engine::fire_tag_trigger(
            db, tenant_id, "contact", contact_id, tag_id, "TagAdded",
        )
        .await;
        crate::lists::evaluator::refresh_dynamic_lists(db, tenant_id).await;
    }
    Ok(applied)
}

/// Record where a contact came from: fill `contacts.source` with the bare channel label (first
/// touch wins) and apply the `Source: <Label>` tag. Returns the tag name written, or `None` when
/// the caller sent nothing.
///
/// The COLUMN carries the vocabulary value (`Inbound Email`), never the tag spelling: `Source: ` is
/// only how a label is spelled as a TAG. The hub's lead-sources rollup reads this column for a row
/// that has no `metadata.source_app`, so the prefixed form read there as an unknown capture app
/// and painted an "Unrecognized source" row in the console (kanban t_6c5be527).
///
/// The write is scoped by `(id, tenant_id)`, so it can only ever touch a row of the workspace that
/// captured the lead — the portfolio rule: a lead captured for a client lands in the client's
/// workspace, never in the admin one.
pub async fn record(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    raw: &str,
) -> Result<Option<String>, AppError> {
    let Some(channel) = label(raw) else {
        return Ok(None);
    };
    let tag = format!("{TAG_PREFIX}{channel}");
    sqlx::query(
        "UPDATE contacts SET source = COALESCE(NULLIF(btrim(source), ''), $3) \
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tenant_id)
    .bind(channel)
    .execute(db)
    .await?;
    let tag_id = ensure_tag(db, tenant_id, &tag, "Source", "#0891B2").await?;
    apply_tag(db, tenant_id, contact_id, tag_id).await?;
    Ok(Some(tag))
}

/// Record one source for many contacts in ONE write (a CSV import of a thousand rows must not
/// refresh every dynamic list a thousand times). The column is first-touch here too, and it holds
/// the bare channel label like [`record`].
pub async fn record_bulk(
    db: &PgPool,
    tenant_id: Uuid,
    contact_ids: &[Uuid],
    raw: &str,
) -> Result<Option<String>, AppError> {
    let Some(channel) = label(raw) else {
        return Ok(None);
    };
    let tag = format!("{TAG_PREFIX}{channel}");
    sqlx::query(
        "UPDATE contacts SET source = COALESCE(NULLIF(btrim(source), ''), $3) \
          WHERE tenant_id = $1 AND id = ANY($2)",
    )
    .bind(tenant_id)
    .bind(contact_ids)
    .bind(channel)
    .execute(db)
    .await?;
    let tag_id = ensure_tag(db, tenant_id, &tag, "Source", "#0891B2").await?;
    sqlx::query(
        "INSERT INTO tag_assignments (id, tag_id, entity_type, entity_id, tenant_id) \
         SELECT uuid_generate_v4(), $2, 'contact', c.id, $1 \
           FROM contacts c WHERE c.tenant_id = $1 AND c.id = ANY($3) \
         ON CONFLICT (tag_id, entity_type, entity_id, tenant_id) DO NOTHING",
    )
    .bind(tenant_id)
    .bind(tag_id)
    .bind(contact_ids)
    .execute(db)
    .await?;
    crate::lists::evaluator::refresh_dynamic_lists(db, tenant_id).await;
    Ok(Some(tag))
}

/// Does this card already carry a customer marker (`Customer` or `<Product> Customer`)?
async fn is_customer(db: &PgPool, tenant_id: Uuid, contact_id: Uuid) -> Result<bool, AppError> {
    let found: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 FROM tag_assignments ta \
           JOIN tags t ON t.id = ta.tag_id AND t.tenant_id = ta.tenant_id \
          WHERE ta.tenant_id = $1 AND ta.entity_type = 'contact' AND ta.entity_id = $2 \
            AND (lower(t.name) = 'customer' OR lower(t.name) LIKE '% customer') \
          LIMIT 1",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_optional(db)
    .await?;
    Ok(found.is_some())
}

/// Record a LEAD capture: the source, plus the `Prospect` lifecycle tag on a card that is not
/// already a customer. This is what puts a freshly captured lead on the "All Prospects" list
/// (rule: tag `Prospect`) without anybody pressing a button.
pub async fn record_lead_capture(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    raw: &str,
) -> Result<Option<String>, AppError> {
    let tag = record(db, tenant_id, contact_id, raw).await?;
    if !is_customer(db, tenant_id, contact_id).await? {
        let prospect = ensure_tag(db, tenant_id, "Prospect", "Lifecycle", "#16A34A").await?;
        apply_tag(db, tenant_id, contact_id, prospect).await?;
    }
    Ok(tag)
}

/// The census a probe reads back: source column + tag names on one contact.
pub async fn read_back(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
) -> Result<serde_json::Value, AppError> {
    let source: Option<String> =
        sqlx::query_scalar("SELECT source FROM contacts WHERE id = $1 AND tenant_id = $2")
            .bind(contact_id)
            .bind(tenant_id)
            .fetch_optional(db)
            .await?
            .flatten();
    let tags: Vec<String> = sqlx::query_scalar(
        "SELECT t.name FROM tag_assignments ta \
           JOIN tags t ON t.id = ta.tag_id AND t.tenant_id = ta.tenant_id \
          WHERE ta.tenant_id = $1 AND ta.entity_type = 'contact' AND ta.entity_id = $2 \
          ORDER BY t.name",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_all(db)
    .await?;
    Ok(json!({"source": source, "tags": tags}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_channel_spelling_reaches_one_label() {
        assert_eq!(label("Facebook page"), Some("Facebook"));
        assert_eq!(label("  FACEBOOK "), Some("Facebook"));
        assert_eq!(label("fb"), Some("Facebook"));
        assert_eq!(label("Source: Facebook"), Some("Facebook"));
        assert_eq!(label("google adwords"), Some("Google"));
        assert_eq!(label("QR code"), Some("QR"));
        assert_eq!(label("web-to-lead"), Some("Web-to-Lead"));
        assert_eq!(label("website form"), Some("Web-to-Lead"));
        assert_eq!(label("csv"), Some("Import"));
        assert_eq!(label("inbound_email"), Some("Inbound Email"));
        assert_eq!(label("funnelswift:funnelswift"), Some("Web-to-Lead"));
        assert_eq!(label("xride-dispatch"), Some("Web-to-Lead"));
        assert_eq!(label("some campaign nobody defined"), Some("Other"));
        assert_eq!(label("   "), None);
    }

    #[test]
    fn the_tag_is_the_one_spelling() {
        assert_eq!(tag_name("fb page").as_deref(), Some("Source: Facebook"));
        assert_eq!(tag_name("").as_deref(), None);
    }

    /// kanban t_6c5be527: the COLUMN holds the bare channel and the TAG holds `Source: <Label>`;
    /// a stored value is a channel under BOTH spellings, and a capture-app slug never reads as one.
    #[test]
    fn a_stored_channel_is_the_vocabulary_value_not_the_tag_spelling() {
        assert_eq!(label("Inbound Email"), Some("Inbound Email"));
        assert_eq!(label("Source: Inbound Email"), Some("Inbound Email"));
        assert_eq!(stored_channel("Inbound Email"), Some("Inbound Email"));
        assert_eq!(
            stored_channel("Source: Inbound Email"),
            Some("Inbound Email")
        );
        assert_eq!(stored_channel("Source: Web-to-Lead"), Some("Web-to-Lead"));
        assert_eq!(stored_channel("Source: Booking"), Some("Booking"));
        assert_eq!(stored_channel("Other"), Some("Other"));
        // A capture-app slug is NOT a channel: it stays a source_app for the hub rollup.
        assert_eq!(stored_channel("funnelswift"), None);
        assert_eq!(stored_channel("adaswift"), None);
        assert_eq!(stored_channel("xride-dispatch"), None);
        assert_eq!(stored_channel(""), None);
        assert_eq!(stored_channel("   "), None);
    }
}
