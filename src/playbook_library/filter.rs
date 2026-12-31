//! THE THREE PROTECTIONS, ENFORCED IN CODE (kanban t_0a9c4d69, Card 18).
//!
//! Copy alone cannot hold these rules: an account edits its own installed messages, so every
//! refusal here is a function the install, the turn-on and the campaign runner all call:
//!
//! 1. **No referral rewards** in Real estate, Law office, Dental and medical and Pharmacy. A playbook
//!    that carries a referral reward is refused there, and the general playbook that offers one
//!    ("Reviews and referrals") is hidden from the Professional services and Health categories
//!    (`catalog::CATEGORIES[].hide_general`).
//! 2. **No private details.** Health, prescription and case information never goes in an email or a
//!    text: a message that names a medicine, a diagnosis or a case detail is refused, and a health
//!    message that mentions an emergency must say to call 911.
//! 3. **Wire fraud.** A real-estate message that gives wiring or bank-account instructions is
//!    refused. A sentence that WARNS ("we will never send or change wiring instructions by email")
//!    is allowed — only an instruction is refused.
//!
//! Plus the government-contracting rule: a playbook for that industry carries tasks and drafts only
//! and can never send a message automatically.

use std::sync::OnceLock;

use regex::Regex;

use super::catalog::{NO_REFERRAL_INDUSTRIES, PRIVATE_INDUSTRIES, REFERRAL_PLAYBOOKS};

const GOVCON_INDUSTRY: &str = "Government contracting";
const REAL_ESTATE_INDUSTRY: &str = "Real estate";

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("a literal pattern this build compiles"))
}

/// One message's text as the filter sees it (owned or borrowed — the install path reads the shared
/// library row from the database, so these are not `&'static str` there).
pub struct MsgText<'a> {
    pub kind: &'a str,
    pub subject: &'a str,
    pub body: &'a str,
}

/// Does this industry refuse referral rewards?
pub fn referral_blocked_industry(industry: &str) -> bool {
    NO_REFERRAL_INDUSTRIES.contains(&industry)
}

/// Does this playbook carry a referral reward (a referral ask or a reward link)?
pub fn carries_referral_reward(name: &str, types: &str, msgs: &[MsgText]) -> bool {
    if REFERRAL_PLAYBOOKS.contains(&name) {
        return true;
    }
    if types.to_ascii_lowercase().contains("referral") {
        return true;
    }
    msgs.iter().any(|m| {
        let t = format!("{} {}", m.subject, m.body).to_ascii_lowercase();
        t.contains("referral") || t.contains("refer a friend") || t.contains("and earn")
    })
}

/// The playbook that asks for a review with no referral and no reward.
pub fn is_review_request(types: &str) -> bool {
    types.to_ascii_lowercase().contains("review request")
}

/// A sales follow-up type (the Card 1 presets that chase a lead for a job).
pub fn is_sales_types(types: &str) -> bool {
    let t = types.to_ascii_lowercase();
    t.contains("new lead follow-up") || t.contains("quote follow-up")
}

/// Government contracting: a playbook for this industry NEVER sends a message automatically.
pub fn govcon_never_autosends(industry: &str) -> bool {
    industry == GOVCON_INDUSTRY
}

/// Every message of a government-contracting playbook is a task or a draft (nothing that sends).
pub fn govcon_messages_are_tasks_or_drafts(msgs: &[MsgText]) -> bool {
    msgs.iter().all(|m| matches!(m.kind, "Task" | "Draft"))
}

// ── 3. WIRE FRAUD ─────────────────────────────────────────────────────────────────────────────

const WIRE_WORDS: &[&str] = &[
    "wire instruction",
    "wiring instruction",
    "wire transfer",
    "wire funds",
    "wire the funds",
    "wire details",
    "wire info",
    "new wire",
    "changed wire",
    "updated wire",
    "send a wire",
    "send the wire",
    "bank account",
    "bank details",
    "banking details",
    "account number",
    "account below",
    "routing number",
    "aba number",
    "swift code",
    "iban",
    "deposit to",
    "transfer to account",
    "transfer funds to",
    "pay by wire",
    "wire payment",
    "account details",
];

const WIRE_NEGATIONS: &[&str] = &[
    "never",
    "will not",
    "won't",
    "do not",
    "don't",
    "cannot",
    "can't",
    "not send",
    "not by email",
    "not be changed",
    "not change",
    "no wire",
    "confirm by phone only",
];

/// True when the sentence is a WARNING about wiring rather than an instruction.
fn wire_warning(sentence: &str) -> bool {
    let s = sentence.to_ascii_lowercase();
    if WIRE_NEGATIONS.iter().any(|n| s.contains(n)) {
        return true;
    }
    // "Call the closing company to confirm any wire details before sending money" — a sentence that
    // asks the reader to CONFIRM by phone and carries no account or routing number.
    (s.contains("confirm") && (s.contains("call") || s.contains("phone")))
        && !has_account_number(sentence)
}

fn has_account_number(sentence: &str) -> bool {
    static NUM: OnceLock<Regex> = OnceLock::new();
    let r = re(&NUM, r"(\d[\d\s-]{5,}\d)");
    if r.is_match(sentence) {
        return true;
    }
    let s = sentence.to_ascii_lowercase();
    s.contains("account number") || s.contains("routing number") || s.contains("aba number")
}

fn wire_indicator(sentence: &str) -> bool {
    let s = sentence.to_ascii_lowercase();
    if WIRE_WORDS.iter().any(|w| s.contains(w)) {
        return true;
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let r = re(
        &RE,
        r"\b(wire|wiring)\b.{0,40}\b(number|account|details|instructions)\b",
    );
    if r.is_match(&s) {
        return true;
    }
    has_account_number(sentence)
        && (s.contains("wire") || s.contains("bank") || s.contains("deposit"))
}

/// The wire-fraud content filter: `None` = allowed, `Some(sentence)` = refused (plain English).
///
/// Sentence by sentence: a sentence that names wiring or a bank account is refused unless it is a
/// warning (a negation such as "never", or a "confirm by phone" pointer that carries no account or
/// routing number). "Has changed" / "use the new" wording is treated as an instruction, never a warning.
pub fn wire_fraud_issue(subject: &str, body: &str) -> Option<String> {
    let text = format!("{subject}\n{body}");
    for sentence in text.split(['.', '!', '?', '\n', ';']) {
        let t = sentence.trim();
        if t.is_empty() {
            continue;
        }
        if !wire_indicator(t) {
            continue;
        }
        if wire_warning(t) {
            continue;
        }
        return Some(
            "This message gives wiring or bank-account instructions. CoreSwift refuses to send \
             wiring or account details by email or text — remove them and tell the customer to \
             call the closing company at a number they already trust to confirm wire details."
                .to_string(),
        );
    }
    None
}

// ── 2. NO PRIVATE DETAILS ─────────────────────────────────────────────────────────────────────

/// Health, prescription and case details that never travel in an email or a text.
const PRIVATE_TERMS: &[&str] = &[
    "diagnosis",
    "diagnosed",
    "prescription",
    "medication",
    "dosage",
    "test result",
    "lab result",
    "medical record",
    "medical history",
    "date of birth",
    "social security",
    "patient id",
    "chart number",
    "case number",
    "case no.",
    "case details",
    "docket",
    "your case is",
    "the case is about",
    "settlement amount",
    "criminal record",
    "police report",
    "immigration status",
    "insurance policy number",
];

const MEDICINE_WORDS: &[&str] = &[
    "oxycodone",
    "hydrocodone",
    "adderall",
    "amoxicillin",
    "insulin",
    "metformin",
    "lisinopril",
    "atorvastatin",
    "gabapentin",
    "albuterol",
    "prednisone",
    "warfarin",
    "antibiotic",
    "tablet",
    "capsule",
    "pills",
];

fn has_dosage(sentence: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let r = re(&RE, r"\b\d+\s?mg\b");
    r.is_match(&sentence.to_ascii_lowercase())
}

/// Phrases that WARN the reader not to send private details — allowed, never refused.
const PRIVACY_WARNINGS: &[&str] = &[
    "don't email",
    "do not email",
    "don't send",
    "do not send",
    "never email",
    "never send",
    "not by email",
    "not in email",
    "please call",
];

/// The private-details content filter for one industry's outbound copy.
///
/// Sentence by sentence: a sentence that carries a private term (a diagnosis, a medicine name, a
/// dosage, a case number …) is refused UNLESS it is a warning not to send such details by email.
/// A health message that mentions an emergency must say to call 911.
pub fn privacy_issue(industry: &str, subject: &str, body: &str) -> Option<String> {
    if !PRIVATE_INDUSTRIES.contains(&industry) {
        return None;
    }
    let text = format!("{subject}\n{body}");
    let refuse = |what: &str| {
        Some(format!(
            "This message carries {what}, and private health, prescription and case details never \
             go in an email or a text. Point the customer to the secure portal or ask them to call."
        ))
    };
    for sentence in text.split(['.', '!', '?', '\n', ';']) {
        let t = sentence.trim();
        if t.is_empty() {
            continue;
        }
        let lower = t.to_ascii_lowercase();
        if PRIVACY_WARNINGS.iter().any(|w| lower.contains(w)) {
            continue;
        }
        if let Some(term) = PRIVATE_TERMS.iter().find(|term| lower.contains(**term)) {
            return refuse(&format!("a private detail (\"{term}\")"));
        }
        if industry == "Pharmacy" {
            if let Some(word) = MEDICINE_WORDS.iter().find(|w| lower.contains(**w)) {
                return refuse(&format!("a medicine name (\"{word}\")"));
            }
            if has_dosage(t) {
                return refuse("a dosage");
            }
        }
        if industry == "Dental and medical"
            && (lower.contains("emergency") || lower.contains("urgent"))
            && !lower.contains("911")
        {
            return Some(
                "A health message that mentions an emergency must tell the reader to call 911. \
                 Add \"If this is an emergency, call 911.\" and try again."
                    .to_string(),
            );
        }
    }
    None
}

/// Every content rule that applies to one outbound message for this industry.
pub fn content_issue(industry: &str, subject: &str, body: &str) -> Option<String> {
    if industry == REAL_ESTATE_INDUSTRY {
        if let Some(issue) = wire_fraud_issue(subject, body) {
            return Some(issue);
        }
    }
    privacy_issue(industry, subject, body)
}

/// Does a playbook with these messages ever send (an Email or a Text message)?
pub fn sends_messages(msgs: &[MsgText]) -> bool {
    msgs.iter().any(|m| matches!(m.kind, "Email" | "Text"))
}

/// The refusal a restricted industry gets when it asks for a referral-reward playbook.
pub fn referral_refusal(industry: &str) -> String {
    format!(
        "Referral rewards stay off in {industry} until a lawyer approves them. Install the \
         \"Review request only\" playbook instead — it asks for a review with no referral and no \
         reward."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_warning_about_wiring_is_allowed_and_an_instruction_is_refused() {
        let warn = "Important: we will never send or change wiring instructions by email. Before \
                    you send money, call the closing company at a number you already trust.";
        assert!(
            wire_fraud_issue("What happens next", warn).is_none(),
            "the closing warning must pass"
        );
        let warn2 = "Call the closing company to confirm any wire details before sending money.";
        assert!(
            wire_fraud_issue("Getting ready", warn2).is_none(),
            "a confirm-by-phone warning must pass"
        );
        let bad =
            "Here are the new wiring instructions: routing number 021000021, account 12345678.";
        assert!(wire_fraud_issue("Your closing", bad).is_some());
        let bad2 =
            "The seller changed banks. Please wire the deposit to account number 98765432 today.";
        assert!(wire_fraud_issue("Deposit", bad2).is_some());
        let bad3 = "Use the new bank details below for the down payment.";
        assert!(wire_fraud_issue("", bad3).is_some());
    }

    #[test]
    fn private_details_are_refused_and_a_phone_or_portal_pointer_passes() {
        assert!(privacy_issue(
            "Pharmacy",
            "Your order",
            "Your oxycodone 10mg is ready for pickup"
        )
        .is_some());
        assert!(privacy_issue("Pharmacy", "", "Your prescription is ready").is_some());
        assert!(privacy_issue("Pharmacy", "", "You have an order ready. Hours and delivery choices: {{link}}. Call if you need delivery.").is_none());
        assert!(privacy_issue("Pharmacy", "Moving to Acme", "We can help you switch. Start here: [Secure form link], or call us. Please don't email health or prescription details.").is_none());
        assert!(privacy_issue(
            "Law office",
            "Update",
            "Your case number 2024-CV-1234 was filed today."
        )
        .is_some());
        assert!(privacy_issue(
            "Law office",
            "Update",
            "We have added an update for you in the secure portal. Please call us."
        )
        .is_none());
        assert!(privacy_issue(
            "Dental and medical",
            "Visit",
            "Your diagnosis is ready to discuss."
        )
        .is_some());
        assert!(privacy_issue(
            "Dental and medical",
            "Visit",
            "If this is an emergency, call 911."
        )
        .is_none());
        assert!(privacy_issue(
            "Dental and medical",
            "Visit",
            "If this is an urgent problem, come in today."
        )
        .is_some());
        assert!(
            privacy_issue("Restaurant", "Table", "Your diagnosis of the menu is spicy").is_none()
        );
    }

    #[test]
    fn restricted_industries_refuse_referral_rewards() {
        for i in [
            "Real estate",
            "Law office",
            "Dental and medical",
            "Pharmacy",
        ] {
            assert!(referral_blocked_industry(i));
        }
        assert!(!referral_blocked_industry("Restaurant"));
        assert!(!referral_blocked_industry("Courier"));
    }
}
