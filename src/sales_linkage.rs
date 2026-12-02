//! `sales_linkage` — a sale either names the person who bought it or says so out loud
//! (kanban t_939b2e68).
//!
//! WHY THIS MODULE EXISTS
//!
//! Everything that feeds a lifetime figure is stored against a CONTACT: a paid booking becomes a
//! `purchases` row through `products::record_booking_purchase`, a won deal through
//! `products::record_deal_purchase`, and both refuse to write when the sale names nobody. That
//! refusal is correct — inventing an owner is how a lifetime value becomes fiction — but it used to
//! be SILENT: measured on the live DB 2026-12-02, 6 of 7 `booking_orders` carried no `contact_id`, so
//! six of seven bookings would have vanished from every lifetime number without a word on any screen.
//! A figure that silently omits most of its basis is worse than no figure: it looks authoritative and
//! it is wrong in the safe-looking direction. David's rule is to report it rather than hide it.
//!
//! Three jobs, all here so the rule is written once:
//!
//!  1. **RESOLVE, deterministically.** An exact email match — or, only when the email matches
//!     nobody, an exact phone match (digits, 10+) — against EXACTLY ONE contact in the sale's own
//!     workspace. No fuzzy matching, no name matching, no "closest" anything: a wrong link corrupts
//!     two customers' numbers at once, so zero matches or several matches stays unlinked.
//!  2. **NEVER link a harness address.** The fleet's reserved class (`example.*`, `*.invalid`,
//!     `*.test`, the fleet's own domains, the probe local-part prefixes — one definition, in
//!     `security::probe_addr`) is not a person. Measured live before this rule existed: an order for
//!     `held-proof@example.invalid` carried a phone number that matched ONE contact, an unrelated
//!     integration-check account, so the naive rule would have put a probe booking on a real
//!     customer's lifetime number.
//!  3. **DISCLOSE what is left.** `unlinked_sales` counts the sales that would have fed a lifetime
//!     figure but name nobody, so the screen that shows the figure can say so beside it instead of
//!     presenting a clean total.
//!
//! THE DOORS THAT CALL THIS are the ones that record money or a win: booking `mark-paid`, the
//! processor's own paid callback (best effort — the money already arrived, so it links but never
//! refuses), a rebooking (carries its parent's person), and the three ways a deal becomes won.
//!
//! WHAT IS *NOT* DONE HERE: opportunities have no email and no phone column, so a deal whose row
//! names nobody cannot be linked at all — there is nothing to match on, and matching a person on the
//! deal's NAME would be exactly the guess this module forbids. Such a deal stays unlinked and the
//! door that closes it refuses in words.

use sqlx::PgPool;
use uuid::Uuid;

/// Which table holds the sale. Every arm here has an email-ish and a phone-ish column; the two
/// spelled out below are the whole set (a `purchases` row already requires a contact).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaleTable {
    BookingOrder,
    SlotBooking,
}

impl SaleTable {
    pub fn as_str(self) -> &'static str {
        match self {
            SaleTable::BookingOrder => "booking_orders",
            SaleTable::SlotBooking => "slot_bookings",
        }
    }

    /// The word a refusal uses for this kind of row.
    pub fn noun(self) -> &'static str {
        match self {
            SaleTable::BookingOrder => "booking",
            SaleTable::SlotBooking => "slot booking",
        }
    }
}

/// What the deterministic match found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Match {
    /// Exactly one contact in this workspace carries this address.
    Email { contact_id: Uuid, evidence: String },
    /// The email matched nobody, and exactly one contact carries this phone number.
    Phone { contact_id: Uuid, evidence: String },
    /// Nobody matched: nothing to link, and nothing guessed.
    NoMatch,
    /// Two or more contacts carry it. A choice here would be a guess, so it is left alone and
    /// reported — this is the case the card's "ambiguous stays unlinked" rule is about.
    Ambiguous { field: &'static str, hits: i64 },
    /// The sale's address belongs to the fleet's harness/reserved class, which is not a person.
    Synthetic,
    /// The row carries neither an address nor a usable phone number.
    NoEvidence,
    /// The sale already names somebody; a re-link must never overwrite that.
    AlreadyLinked(Uuid),
}

impl Match {
    pub fn contact_id(&self) -> Option<Uuid> {
        match self {
            Match::Email { contact_id, .. } | Match::Phone { contact_id, .. } => Some(*contact_id),
            Match::AlreadyLinked(id) => Some(*id),
            _ => None,
        }
    }

    pub fn linked_by(&self) -> Option<&'static str> {
        match self {
            Match::Email { .. } => Some("email"),
            Match::Phone { .. } => Some("phone"),
            _ => None,
        }
    }

    pub fn evidence(&self) -> Option<String> {
        match self {
            Match::Email { evidence, .. } | Match::Phone { evidence, .. } => Some(evidence.clone()),
            _ => None,
        }
    }

    /// True when this match is the one that was WRITTEN to the row (not a pre-existing link).
    pub fn is_new_link(&self) -> bool {
        matches!(self, Match::Email { .. } | Match::Phone { .. })
    }
}

/// The buyer as the row spells them, and whoever it already names.
struct Buyer {
    email: Option<String>,
    phone: Option<String>,
    name: String,
    contact_id: Option<Uuid>,
}

async fn buyer_of(
    db: &PgPool,
    tenant_id: Uuid,
    table: SaleTable,
    id: Uuid,
) -> Result<Option<Buyer>, sqlx::Error> {
    // One literal per arm on purpose: gate rule 5d refuses run-time-built SQL, and a table name is
    // exactly the kind of value that must not be concatenated into a statement.
    match table {
        SaleTable::BookingOrder => {
            let row: Option<(Option<String>, Option<String>, Option<String>, Option<Uuid>)> =
                sqlx::query_as(
                    "SELECT customer_email, phone, customer_name, contact_id
                       FROM booking_orders WHERE id = $1 AND tenant_id = $2",
                )
                .bind(id)
                .bind(tenant_id)
                .fetch_optional(db)
                .await?;
            Ok(row.map(|(email, phone, name, contact_id)| Buyer {
                email,
                phone,
                name: name.unwrap_or_default(),
                contact_id,
            }))
        }
        SaleTable::SlotBooking => {
            let row: Option<(Option<String>, Option<String>, Option<String>, Option<Uuid>)> =
                sqlx::query_as(
                    "SELECT contact_email, contact_phone, contact_name, contact_id
                       FROM slot_bookings WHERE id = $1 AND tenant_id = $2",
                )
                .bind(id)
                .bind(tenant_id)
                .fetch_optional(db)
                .await?;
            Ok(row.map(|(email, phone, name, contact_id)| Buyer {
                email,
                phone,
                name: name.unwrap_or_default(),
                contact_id,
            }))
        }
    }
}

/// Resolve an address/phone pair to the one contact it names, or say why it cannot.
///
/// The order is fixed and the fallbacks are deliberate:
///   * a harness address is refused outright, before any lookup;
///   * the EMAIL is asked first, and its answer is final — one match links, several matches are
///     ambiguous (never quietly replaced by a phone guess), zero matches falls through;
///   * the PHONE is asked only after the email matched nobody, needs at least 10 digits, and is
///     compared on digits alone (`+1 (321) 555-0100` == `3215550100`).
pub async fn resolve(
    db: &PgPool,
    tenant_id: Uuid,
    email: Option<&str>,
    phone: Option<&str>,
    name: &str,
) -> Result<Match, sqlx::Error> {
    let email = email.map(str::trim).filter(|e| !e.is_empty());
    let phone = phone.map(str::trim).filter(|p| !p.is_empty());

    if let Some(addr) = email {
        if crate::security::probe_addr::synthetic_requester(addr, name).is_some() {
            return Ok(Match::Synthetic);
        }
    }

    if let Some(addr) = email {
        let hits: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM contacts
              WHERE tenant_id = $1 AND email IS NOT NULL AND lower(email) = lower($2)",
        )
        .bind(tenant_id)
        .bind(addr)
        .fetch_all(db)
        .await?;
        match hits.len() {
            1 => {
                return Ok(Match::Email {
                    contact_id: hits[0],
                    evidence: addr.to_ascii_lowercase(),
                })
            }
            0 => {}
            n => {
                return Ok(Match::Ambiguous {
                    field: "email",
                    hits: n as i64,
                })
            }
        }
    }

    if let Some(raw) = phone {
        let digits: String = raw.chars().filter(char::is_ascii_digit).collect();
        if digits.len() >= 10 {
            let hits: Vec<Uuid> = sqlx::query_scalar(
                "SELECT id FROM contacts
                  WHERE tenant_id = $1 AND phone IS NOT NULL
                    AND regexp_replace(phone, '[^0-9]', '', 'g') = $2",
            )
            .bind(tenant_id)
            .bind(&digits)
            .fetch_all(db)
            .await?;
            match hits.len() {
                1 => {
                    return Ok(Match::Phone {
                        contact_id: hits[0],
                        evidence: raw.to_string(),
                    })
                }
                0 => {}
                n => {
                    return Ok(Match::Ambiguous {
                        field: "phone",
                        hits: n as i64,
                    })
                }
            }
        }
    }

    if email.is_none() && phone.is_none() {
        return Ok(Match::NoEvidence);
    }
    Ok(Match::NoMatch)
}

/// Write a resolved link onto the row, with HOW and WHEN it was decided (auditable, never inferred).
async fn write_link(
    db: &PgPool,
    tenant_id: Uuid,
    table: SaleTable,
    id: Uuid,
    contact_id: Uuid,
    by: &str,
    evidence: &str,
) -> Result<(), sqlx::Error> {
    match table {
        SaleTable::BookingOrder => {
            sqlx::query(
                "UPDATE booking_orders
                    SET contact_id = $3, linked_by = $4, linked_at = now(), linked_evidence = $5
                  WHERE id = $1 AND tenant_id = $2 AND contact_id IS NULL",
            )
            .bind(id)
            .bind(tenant_id)
            .bind(contact_id)
            .bind(by)
            .bind(evidence)
            .execute(db)
            .await?;
        }
        SaleTable::SlotBooking => {
            sqlx::query(
                "UPDATE slot_bookings
                    SET contact_id = $3, linked_by = $4, linked_at = now(), linked_evidence = $5
                  WHERE id = $1 AND tenant_id = $2 AND contact_id IS NULL",
            )
            .bind(id)
            .bind(tenant_id)
            .bind(contact_id)
            .bind(by)
            .bind(evidence)
            .execute(db)
            .await?;
        }
    }
    Ok(())
}

/// Try to give a sale row its person, deterministically. Safe to call on every write: a row that
/// already names somebody is left exactly as it is.
pub async fn link_sale(
    db: &PgPool,
    tenant_id: Uuid,
    table: SaleTable,
    id: Uuid,
) -> Result<Match, sqlx::Error> {
    let Some(buyer) = buyer_of(db, tenant_id, table, id).await? else {
        return Ok(Match::NoMatch);
    };
    if let Some(existing) = buyer.contact_id {
        return Ok(Match::AlreadyLinked(existing));
    }
    let found = resolve(
        db,
        tenant_id,
        buyer.email.as_deref(),
        buyer.phone.as_deref(),
        &buyer.name,
    )
    .await?;
    if let (Some(contact_id), Some(by), Some(evidence)) =
        (found.contact_id(), found.linked_by(), found.evidence())
    {
        write_link(db, tenant_id, table, id, contact_id, by, &evidence).await?;
    }
    Ok(found)
}

/// Attach a contact a PERSON chose (the console asked for one in the same step). Refused when the
/// contact is not on this account, and never overwrites a link that is already there.
pub async fn attach_contact(
    db: &PgPool,
    tenant_id: Uuid,
    table: SaleTable,
    id: Uuid,
    contact_id: Uuid,
    by: &str,
    evidence: &str,
) -> Result<bool, sqlx::Error> {
    let exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM contacts WHERE id = $1 AND tenant_id = $2")
            .bind(contact_id)
            .bind(tenant_id)
            .fetch_optional(db)
            .await?;
    if exists.is_none() {
        return Ok(false);
    }
    write_link(db, tenant_id, table, id, contact_id, by, evidence).await?;
    Ok(true)
}

/// Sales on this account that WOULD feed a lifetime figure but name nobody — the disclosure that
/// belongs beside the figure. `orders_without_contact` is the wider number: every booking that names
/// nobody, paid or not, because those are the ones the mark-paid door will refuse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UnlinkedSales {
    pub booking_orders: i64,
    pub won_deals: i64,
    pub slot_bookings: i64,
    pub orders_without_contact: i64,
}

impl UnlinkedSales {
    pub fn total(&self) -> i64 {
        self.booking_orders + self.won_deals + self.slot_bookings
    }

    pub fn is_clean(&self) -> bool {
        self.total() == 0
    }

    /// The sentence that belongs next to the figure, or `None` when there is nothing to disclose.
    /// Written server-side so no client can render a clean total by forgetting to phrase it.
    pub fn caption(&self) -> Option<String> {
        let total = self.total();
        if total == 0 {
            return None;
        }
        let mut parts: Vec<String> = Vec::new();
        let mut push = |n: i64, one: &str, many: &str| {
            if n > 0 {
                parts.push(if n == 1 {
                    format!("{n} {one}")
                } else {
                    format!("{n} {many}")
                });
            }
        };
        push(self.booking_orders, "paid booking", "paid bookings");
        push(self.won_deals, "won deal", "won deals");
        push(
            self.slot_bookings,
            "paid slot booking",
            "paid slot bookings",
        );
        Some(format!(
            "This account also holds {total} sale{} recorded without a contact ({}). \
             {} not counted in this figure or in anybody else's — attach the person to {} to bring \
             {} in.",
            if total == 1 { "" } else { "s" },
            parts.join(", "),
            if total == 1 { "It is" } else { "They are" },
            if total == 1 { "it" } else { "each sale" },
            if total == 1 { "it" } else { "them" },
        ))
    }
}

/// Measure the disclosure. One round trip, tenant-scoped, reads only what already exists.
pub async fn unlinked_sales(db: &PgPool, tenant_id: Uuid) -> Result<UnlinkedSales, sqlx::Error> {
    let row: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT
           (SELECT count(*) FROM booking_orders
             WHERE tenant_id = $1 AND contact_id IS NULL
               AND payment_status = 'paid' AND COALESCE(total_cents, 0) > 0),
           (SELECT count(*) FROM opportunities
             WHERE tenant_id = $1 AND contact_id IS NULL
               AND is_won = true AND COALESCE(value, 0) > 0),
           (SELECT count(*) FROM slot_bookings
             WHERE tenant_id = $1 AND contact_id IS NULL AND COALESCE(price_paid, 0) > 0),
           (SELECT count(*) FROM booking_orders
             WHERE tenant_id = $1 AND contact_id IS NULL)",
    )
    .bind(tenant_id)
    .fetch_one(db)
    .await?;
    Ok(UnlinkedSales {
        booking_orders: row.0,
        won_deals: row.1,
        slot_bookings: row.2,
        orders_without_contact: row.3,
    })
}

/// The words an operator reads when the mark-paid door will not record a sale nobody owns.
///
/// "A refusal in words beats a silent under-count" — and the words have to be actionable, so each
/// case names the reason AND the remedy instead of one generic error.
pub fn booking_refusal(found: &Match, email: Option<&str>) -> String {
    let address = email
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(|e| format!(" (the address on it is {e})"))
        .unwrap_or_default();
    match found {
        Match::Ambiguous { field, hits } => format!(
            "Nothing was linked automatically: the {field} on this booking matches {hits} contacts \
             on this account, and picking one would put the money on the wrong customer. Choose the \
             person this booking belongs to, then mark it paid."
        ),
        Match::Synthetic => format!(
            "This booking was made from a test address{address}, so it names no person — a test \
             booking never counts toward a lifetime value. Mark it paid only after attaching the real \
             person it belongs to."
        ),
        Match::NoEvidence => "This booking names nobody — it has no email and no phone on it — so \
             marking it paid would record money that counts toward no one's lifetime value. Attach \
             the person it belongs to, then mark it paid."
            .to_string(),
        _ => format!(
            "This booking has no contact attached{address}, so marking it paid would record money \
             that counts toward nobody's lifetime value. Attach the person this booking belongs to \
             (choose a contact, or add them), then mark it paid."
        ),
    }
}

/// The words an operator reads when a deal is being closed as WON with nobody on it. A deal row has
/// no email and no phone, so this door cannot resolve its way out — it can only refuse, in words.
pub fn deal_refusal(deal_name: &str) -> String {
    let name = deal_name.trim();
    let named = if name.is_empty() {
        "This deal".to_string()
    } else {
        format!("The deal “{name}”")
    };
    format!(
        "{named} has no contact attached, so closing it as won would record a sale that counts \
         toward nobody's lifetime value. Attach the person to the deal, then close it again."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clean_account_has_nothing_to_disclose() {
        let clean = UnlinkedSales::default();
        assert!(clean.is_clean());
        assert_eq!(clean.caption(), None);
    }

    #[test]
    fn the_caption_names_the_count_and_the_kinds() {
        let s = UnlinkedSales {
            booking_orders: 1,
            won_deals: 2,
            slot_bookings: 0,
            orders_without_contact: 4,
        };
        assert_eq!(s.total(), 3);
        let c = s.caption().unwrap();
        assert!(c.contains("3 sales recorded without a contact"), "{c}");
        assert!(c.contains("1 paid booking"), "{c}");
        assert!(c.contains("2 won deals"), "{c}");
        assert!(c.contains("not counted in this figure"), "{c}");
        // singular grammar
        let one = UnlinkedSales {
            booking_orders: 1,
            ..Default::default()
        };
        let c1 = one.caption().unwrap();
        assert!(c1.contains("1 sale recorded without a contact"), "{c1}");
        assert!(c1.contains("It is not counted"), "{c1}");
    }

    #[test]
    fn a_refusal_always_names_the_remedy() {
        for m in [
            Match::NoMatch,
            Match::NoEvidence,
            Match::Synthetic,
            Match::Ambiguous {
                field: "phone",
                hits: 2,
            },
        ] {
            let words = booking_refusal(&m, Some("a@b.com"));
            assert!(
                words.contains("contact") || words.contains("person"),
                "no remedy in: {words}"
            );
        }
    }

    #[test]
    fn a_won_deal_refusal_names_the_deal() {
        let words = deal_refusal("XRide window: Tampa to Tampa");
        assert!(words.contains("XRide window"), "{words}");
        assert!(words.contains("Attach the person"), "{words}");
    }
}
