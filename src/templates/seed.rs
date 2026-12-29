//! The 27-template lifecycle library, seeded per workspace as DRAFTS (kanban t_cf475ea4, spec A).
//!
//! One row per template per workspace in `campaign_templates`, keyed by a STABLE code (MKT-01…).
//! The name, category and steps are editable; the code never changes. Seeding writes NOTHING that can
//! send: every row is `draft`, and a template only becomes a campaign through an explicit install,
//! which itself creates a `draft` campaign. A brand-new account gets its plan's templates installed as
//! drafts at sign-up (the one exception, and still drafts — see `install_for_plan`).

use sqlx::PgConnection;
use uuid::Uuid;

use super::packs::PACK_TEMPLATES;

/// One editable step in a seed template. `wait_hours` is a decision point (the person's behaviour
/// decides the next arm); `None` means the sequence simply continues after `delay_days`.
pub struct SeedStep {
    pub purpose: &'static str,
    /// How this step is sent: `email` (default, every step authored before the channel existed) or
    /// `sms`. An `sms` step sends `body` as the text; `subject` is empty and ignored.
    pub channel: &'static str,
    pub subject: &'static str,
    pub body: &'static str,
    pub delay_days: i32,
}

/// One seeded template.
pub struct SeedTemplate {
    pub code: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub goal: &'static str,
    pub min_rank: i32,
    pub trigger_event: Option<&'static str>,
    pub steps: &'static [SeedStep],
    pub stop_conditions: &'static [&'static str],
    pub variants: &'static [&'static str],
    pub learnings: &'static [&'static str],
}

/// The five category rows every workspace starts with. Rows (not an enum) because a name is editable.
pub const CATEGORIES: [&str; 5] = ["Generic", "Agency", "SaaS", "Local Directory", "E-Commerce"];

/// The eight VERTICAL PACKS, in build order (Muse 9624: HVAC first, plumbing second in a
/// family-owned voice, then the rest). Each is a category ROW — renamable, and assignable to a plan
/// through `template_categories.min_plan_rank` — and each own pack of lifecycle templates
/// (`packs.rs`). A workspace installs the pack it wants; a brand-new account does NOT get a vertical
/// pack installed for it, because a restaurant has no use for a dental no-show sequence.
pub const VERTICAL_PACKS: [&str; 8] = [
    "HVAC",
    "Plumbing",
    "Dental",
    "Salon",
    "Real Estate",
    "Restaurant",
    "Legal",
    "Courier",
];

/// The plan rank a vertical pack starts at (editable per workspace on the category row). Starter and
/// above may install a vertical pack; the base 27-template library stays free.
pub const PACK_DEFAULT_RANK: i32 = 1;

const STOP: &[&str] = &[
    "stop when the person buys (purchase / order.completed)",
    "stop when the person replies",
    "stop when the person unsubscribes or is suppressed",
];
/// kanban t_6adfc57b: the quote follow-up also stops the moment the quote is accepted.
const QUOTE_STOP: &[&str] = &[
    "stop when the quote is accepted",
    "stop when the person buys (purchase / order.completed)",
    "stop when the person replies",
    "stop when the person unsubscribes or is suppressed",
];
const VARIANTS_BASE: &[&str] = &[
    "shorter (one paragraph, one ask)",
    "warmer (first-person, no pitch)",
];
const LEARNINGS_BASE: &[&str] = &[
    "one ask per email",
    "the first line carries the reason to read",
];

const fn st(
    purpose: &'static str,
    subject: &'static str,
    body: &'static str,
    delay_days: i32,
) -> SeedStep {
    SeedStep {
        purpose,
        channel: "email",
        subject,
        body,
        delay_days,
    }
}

/// One SMS step: no subject, body is the text. Short by construction — a text that needs three
/// screens is an email (see `handlers::clean_steps`, which refuses an SMS body over 480 characters).
const fn sms(purpose: &'static str, body: &'static str, delay_days: i32) -> SeedStep {
    SeedStep {
        purpose,
        channel: "sms",
        subject: "",
        body,
        delay_days,
    }
}

/// 27 sequences across the lifecycle. Bodies are plain text with catalogue merge tokens only
/// (`{{contact.first_name}}` etc.); a `[AMBER: …]` marker is a field the operator must resolve before
/// the sequence can be activated (spec E), and activation names it.
pub const TEMPLATES: &[SeedTemplate] = &[
    // ── Generic ────────────────────────────────────────────────────────────────────────────────
    SeedTemplate {
        code: "MKT-01",
        name: "New lead welcome",
        category: "Generic",
        description: "Two emails in the first three days: a welcome and one gentle second touch.",
        goal: "a reply from a new lead",
        min_rank: 0,
        trigger_event: Some("lead.created"),
        steps: &[
            st(
                "welcome and ask one question",
                "Welcome, {{contact.first_name}}",
                "Hi {{contact.first_name}},\n\nThanks for reaching out to {{business.name}}. So I point you at the right thing: what are you trying to fix first?\n\n— {{sender.name}}",
                0,
            ),
            st(
                "second touch with a concrete offer",
                "Still thinking it over?",
                "Hi {{contact.first_name}},\n\nNo rush — if it helps, I can send a one-page summary of how we handle this. Want it?\n\n— {{sender.name}}",
                2,
            ),
            sms(
                "short third touch",
                "Hi {{contact.first_name}}, just checking my note reached you. One line back is enough. — {{sender.name}}",
                3,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-06",
        name: "Review request after a win",
        category: "Generic",
        description: "One ask after the work lands, one reminder. Never before the outcome.",
        goal: "a public review",
        min_rank: 0,
        trigger_event: Some("project.completed"),
        steps: &[
            st(
                "ask for the review",
                "Would you leave us a few words?",
                "Hi {{contact.first_name}},\n\nIt was a pleasure working with you. If you have two minutes, a short review helps the next person decide: {{business.review_link}}\n\n— {{sender.name}}",
                1,
            ),
            st(
                "one reminder",
                "Quick nudge on the review",
                "Hi {{contact.first_name}},\n\nJust bringing this back to the top of your inbox: {{business.review_link}}\n\nEither way, thank you.\n\n— {{sender.name}}",
                5,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-10",
        name: "SaaS onboarding, day one",
        category: "SaaS",
        description: "The first-day path: one account step, one reason to come back.",
        goal: "the account's first real action",
        min_rank: 0,
        trigger_event: Some("signup.completed"),
        steps: &[
            st(
                "first login help",
                "Your first five minutes in {{business.name}}",
                "Hi {{contact.first_name}},\n\nWelcome aboard. The fastest path is one import and one campaign — everything else can wait.\n\nReply to this email if you want me to walk you through it.\n\n— {{sender.name}}",
                0,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-18",
        name: "Directory listing claim",
        category: "Local Directory",
        description: "Invite a listed business to claim its free listing.",
        goal: "a claimed listing",
        min_rank: 0,
        trigger_event: Some("listing.created"),
        steps: &[
            st(
                "claim invitation",
                "Your listing is live — claim it",
                "Hi {{contact.first_name}},\n\nYour listing is live on {{business.name}}. Claiming it takes a minute and lets you answer reviews and update your hours: {{business.website}}\n\n— {{sender.name}}",
                0,
            ),
            st(
                "reminder",
                "One minute to claim your listing",
                "Hi {{contact.first_name}},\n\nYour listing is still unclaimed. Claiming is free: {{business.website}}\n\n— {{sender.name}}",
                4,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-23",
        name: "Post-purchase thank you",
        category: "E-Commerce",
        description: "A thank-you and a review ask, sent after the order lands.",
        goal: "a repeat order or a review",
        min_rank: 0,
        trigger_event: Some("purchase"),
        steps: &[
            st(
                "thank you and set expectations",
                "Thanks for your order",
                "Hi {{contact.first_name}},\n\nThanks for ordering from {{business.name}}. Your order is on its way and I will email tracking as soon as it moves.\n\n— {{sender.name}}",
                0,
            ),
            st(
                "review ask",
                "How did we do?",
                "Hi {{contact.first_name}},\n\nNow that it has arrived: a short review genuinely helps us. {{business.review_link}}\n\n— {{sender.name}}",
                7,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    // ── rank 1 ────────────────────────────────────────────────────────────────────────────────
    SeedTemplate {
        code: "MKT-02",
        name: "Missed call text-back",
        category: "Local Directory",
        description: "When a call is missed, follow up in writing before the lead cools.",
        goal: "a booked call",
        min_rank: 1,
        trigger_event: Some("call.missed"),
        steps: &[
            sms(
                "text-back follow-up",
                "Hi {{contact.first_name}}, sorry we missed your call at {{business.name}}. We cover [AMBER: your service area]. Reply with a good time and we will call you back. — {{sender.name}}",
                0,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-03",
        name: "Quote follow-up",
        category: "Agency",
        description: "Starts 3 days after a quote is sent if it has not been accepted: clarify, prove, then close the loop.",
        goal: "a signed quote",
        min_rank: 1,
        trigger_event: Some("quote.not_accepted"),
        steps: &[
            st(
                "check the quote landed",
                "Did the quote land?",
                "Hi {{contact.first_name}},\n\nJust checking the quote reached you — happy to walk through any line that looks off.\n\n— {{sender.name}}",
                0,
            ),
            st(
                "proof and one question",
                "The bit most people ask about",
                "Hi {{contact.first_name}},\n\nMost people ask about the timeline. We can usually start within [AMBER: your lead time]. Worth a 15-minute call?\n\n— {{sender.name}}",
                2,
            ),
            st(
                "close the loop",
                "Should I close this out?",
                "Hi {{contact.first_name}},\n\nI do not want to keep emailing if the timing is wrong. Should I close this out, or pick it up next quarter?\n\n— {{sender.name}}",
                5,
            ),
        ],
        stop_conditions: QUOTE_STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-04",
        name: "Appointment reminder",
        category: "Generic",
        description: "A day-before and a day-of reminder that reduces no-shows.",
        goal: "an attended appointment",
        min_rank: 1,
        trigger_event: Some("appointment.booked"),
        steps: &[
            st(
                "day before reminder",
                "Tomorrow: your appointment",
                "Hi {{contact.first_name}},\n\nA reminder that we are booked for tomorrow. If anything changed, reply and we will move it.\n\n— {{sender.name}}",
                0,
            ),
            sms(
                "day-of confirmation",
                "Hi {{contact.first_name}}, see you today at {{business.name}}. Reply here if you need to move it. — {{sender.name}}",
                1,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-05",
        name: "No-show rebook",
        category: "Generic",
        description: "One rebook ask after a missed appointment, then one last try.",
        goal: "a rebooked appointment",
        min_rank: 1,
        trigger_event: Some("appointment.no_show"),
        steps: &[
            sms(
                "rebook ask",
                "Hi {{contact.first_name}}, sorry we missed you today. Want another slot? {{business.calendar_link}} — {{sender.name}}",
                0,
            ),
            st(
                "last try",
                "Still want to keep this on the books?",
                "Hi {{contact.first_name}},\n\nI will stop chasing after this one. If it is still useful, here is the calendar: {{business.calendar_link}}\n\n— {{sender.name}}",
                3,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-07",
        name: "Referral ask",
        category: "Generic",
        description: "A referral request after a good outcome, with the ask made easy.",
        goal: "an introduced lead",
        min_rank: 1,
        trigger_event: Some("project.completed"),
        steps: &[
            st(
                "referral ask",
                "Know one person we should help?",
                "Hi {{contact.first_name}},\n\nGlad this landed well. If one person comes to mind who has the same problem, an introduction is the best compliment you could give us.\n\n— {{sender.name}}",
                3,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-08",
        name: "30-day win-back",
        category: "Generic",
        description: "Wake up a quiet customer a month after the last touch.",
        goal: "a revived conversation",
        min_rank: 1,
        trigger_event: Some("customer.inactive_30d"),
        steps: &[
            st(
                "reason to reply",
                "It has been a month",
                "Hi {{contact.first_name}},\n\nIt has been a month since we last spoke. Has anything changed on your side that we should pick back up?\n\n— {{sender.name}}",
                0,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-11",
        name: "SaaS activation nudge",
        category: "SaaS",
        description: "Day three: one concrete action, aimed at the account that has not started.",
        goal: "the first successful send / import",
        min_rank: 1,
        trigger_event: Some("signup.activated"),
        steps: &[
            st(
                "activation nudge",
                "One thing to try today",
                "Hi {{contact.first_name}},\n\nIf you have not sent anything yet, start with a single import — five contacts is enough to see it work. I can sit with you for ten minutes if that is easier.\n\n— {{sender.name}}",
                3,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-12",
        name: "Trial ending",
        category: "SaaS",
        description: "Two emails before a trial ends, one after.",
        goal: "a converted trial",
        min_rank: 1,
        trigger_event: Some("trial.ending"),
        steps: &[
            st(
                "value recap",
                "Your trial ends in three days",
                "Hi {{contact.first_name}},\n\nYour trial ends in three days. Here is what you built so far — it all stays if you pick a plan.\n\nReply and I will send the right link.\n\n— {{sender.name}}",
                0,
            ),
            st(
                "last call",
                "Trial ends tomorrow",
                "Hi {{contact.first_name}},\n\nTomorrow your trial ends. If you want to keep the work, pick a plan today: {{app.url}}\n\n— {{sender.name}}",
                2,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-15",
        name: "Proposal follow-up",
        category: "Agency",
        description: "After a proposal is sent: confirm receipt, offer a call, then a decision ask.",
        goal: "an approved proposal",
        min_rank: 1,
        trigger_event: Some("proposal.sent"),
        steps: &[
            st(
                "confirm receipt",
                "Proposal sent — any questions?",
                "Hi {{contact.first_name}},\n\nThe proposal is in your inbox. The one line worth reading twice is the timeline — happy to talk it through.\n\n— {{sender.name}}",
                2,
            ),
            st(
                "decision ask",
                "Where does this land?",
                "Hi {{contact.first_name}},\n\nIs this a yes, a no, or a not yet? Any of the three is fine — I just need to know whether to hold the slot.\n\n— {{sender.name}}",
                5,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-16",
        name: "Monthly client report",
        category: "Agency",
        description: "A monthly note that turns a report into a conversation.",
        goal: "a retained, informed client",
        min_rank: 1,
        trigger_event: Some("report.published"),
        steps: &[
            st(
                "report cover note",
                "This month, in one paragraph",
                "Hi {{contact.first_name}},\n\nThis month's report is ready. The headline: what moved, what did not, and the one thing I want to change next month.\n\n— {{sender.name}}",
                0,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-19",
        name: "Listing upgrade offer",
        category: "Local Directory",
        description: "Offer a featured placement to a claimed free listing.",
        goal: "an upgraded listing",
        min_rank: 1,
        trigger_event: Some("listing.claimed"),
        steps: &[
            st(
                "upgrade value",
                "Get seen above the fold",
                "Hi {{contact.first_name}},\n\nYour listing is live. A featured placement puts it above the free results in your category.\n\n— {{sender.name}}",
                2,
            ),
            st(
                "offer with a deadline",
                "Featured placement, [AMBER: the offer end date]",
                "Hi {{contact.first_name}},\n\nIf featured placement is interesting, this offer runs until [AMBER: the offer end date]. Reply and I will switch it on.\n\n— {{sender.name}}",
                5,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-21",
        name: "Abandoned cart",
        category: "E-Commerce",
        description: "Three touches after a cart is left: reminder, proof, last call.",
        goal: "a completed order",
        min_rank: 1,
        trigger_event: Some("cart.abandoned"),
        steps: &[
            st(
                "cart reminder",
                "You left something behind",
                "Hi {{contact.first_name}},\n\nYour cart is still saved at {{business.name}}. Want me to send the checkout link? Reply yes and it is on its way.\n\n— {{sender.name}}",
                1,
            ),
            st(
                "answer the hesitation",
                "Questions before you check out?",
                "Hi {{contact.first_name}},\n\nIf something held you back — sizing, delivery, returns — reply and I will answer it straight.\n\n— {{sender.name}}",
                2,
            ),
            sms(
                "cart text reminder",
                "Hi {{contact.first_name}}, your cart is still saved at {{business.name}}. Reply and I will send the checkout link. — {{sender.name}}",
                3,
            ),
            st(
                "last call",
                "Last nudge on your cart",
                "Hi {{contact.first_name}},\n\nI will stop here. If you still want it, reply and I will send the link.\n\n— {{sender.name}}",
                4,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-25",
        name: "Customer win-back",
        category: "E-Commerce",
        description: "Bring a lapsed buyer back with a reason, not a discount first.",
        goal: "a repeat order",
        min_rank: 1,
        trigger_event: Some("customer.inactive_60d"),
        steps: &[
            st(
                "reason to return",
                "Something new since your last order",
                "Hi {{contact.first_name}},\n\nIt has been a while. We have added a few things since your last order — this is the one most people come back for: {{business.website}}\n\n— {{sender.name}}",
                0,
            ),
            st(
                "incentive",
                "A thank-you for coming back",
                "Hi {{contact.first_name}},\n\nIf you have been waiting for a reason: [AMBER: the returning-customer offer]. It is yours if you want it.\n\n— {{sender.name}}",
                6,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    // ── rank 2 ────────────────────────────────────────────────────────────────────────────────
    SeedTemplate {
        code: "MKT-09",
        name: "90-day win-back",
        category: "Generic",
        description: "The long win-back: acknowledge the gap, offer a fresh start.",
        goal: "a reopened conversation",
        min_rank: 2,
        trigger_event: Some("customer.inactive_90d"),
        steps: &[
            st(
                "acknowledge the gap",
                "It has been a quarter",
                "Hi {{contact.first_name}},\n\nA quarter is a long time. If the problem we solved is back, or a different one is, I would like to hear it.\n\n— {{sender.name}}",
                0,
            ),
            st(
                "fresh start",
                "A clean slate",
                "Hi {{contact.first_name}},\n\nIf now is the moment, reply with one line about what changed and I will pick it up from there.\n\n— {{sender.name}}",
                5,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-13",
        name: "Upgrade nudge",
        category: "SaaS",
        description: "A usage-based upgrade ask for an account that has outgrown its plan.",
        goal: "an upgraded plan",
        min_rank: 2,
        trigger_event: Some("usage.limit_reached"),
        steps: &[
            st(
                "name the ceiling",
                "You have hit the ceiling of your plan",
                "Hi {{contact.first_name}},\n\nYou are using the top of your current plan. The next tier removes the limit rather than raising it — want me to show you the difference?\n\n— {{sender.name}}",
                0,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-14",
        name: "Churn save",
        category: "SaaS",
        description: "Two emails when a cancellation is started: understand, then offer a path.",
        goal: "a saved account",
        min_rank: 2,
        trigger_event: Some("subscription.cancel_started"),
        steps: &[
            st(
                "understand the reason",
                "Before you go — what did we miss?",
                "Hi {{contact.first_name}},\n\nI saw the cancellation. One line about what did not work would genuinely help us, even if you still leave.\n\n— {{sender.name}}",
                0,
            ),
            st(
                "offer a path",
                "A smaller step instead of leaving",
                "Hi {{contact.first_name}},\n\nIf cost is the issue, we can move you to a smaller plan rather than close the account. Reply and I will set it up.\n\n— {{sender.name}}",
                2,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-17",
        name: "Retainer upsell",
        category: "Agency",
        description: "Turn a project client into a retainer with a specific proposal.",
        goal: "a signed retainer",
        min_rank: 2,
        trigger_event: Some("project.completed"),
        steps: &[
            st(
                "the retainer case",
                "What keeping this running looks like",
                "Hi {{contact.first_name}},\n\nNow that the project is done, the next question is who keeps it running. I put together a monthly option that does exactly that.\n\n— {{sender.name}}",
                3,
            ),
            st(
                "specific ask",
                "A monthly slot, held for you",
                "Hi {{contact.first_name}},\n\nI can hold one retainer slot for you this month. Want the one-page scope?\n\n— {{sender.name}}",
                7,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-20",
        name: "Listing renewal",
        category: "Local Directory",
        description: "Renewal reminders at 30, 7 and 1 day before a listing expires.",
        goal: "a renewed listing",
        min_rank: 2,
        trigger_event: Some("listing.renewal_due"),
        steps: &[
            st(
                "30-day renewal",
                "Your listing renews in 30 days",
                "Hi {{contact.first_name}},\n\nYour featured listing renews in 30 days. No action needed to keep it — reply if you want to change anything.\n\n— {{sender.name}}",
                0,
            ),
            st(
                "7-day renewal",
                "One week left on your listing",
                "Hi {{contact.first_name}},\n\nOne week left. Renewing keeps the same placement and the reviews you have collected.\n\n— {{sender.name}}",
                23,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-22",
        name: "Browse abandon",
        category: "E-Commerce",
        description: "Follow up on a viewed product that was never added to a cart.",
        goal: "a cart started",
        min_rank: 2,
        trigger_event: Some("product.viewed_no_cart"),
        steps: &[
            st(
                "product follow-up",
                "Still looking at this one?",
                "Hi {{contact.first_name}},\n\nYou looked at this a couple of times. If you have a question, reply — I would rather answer it than have you guess: {{business.website}}\n\n— {{sender.name}}",
                1,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-24",
        name: "Back in stock",
        category: "E-Commerce",
        description: "Tell the people who wanted it that it is back, and only them.",
        goal: "a purchase of the restocked item",
        min_rank: 2,
        trigger_event: Some("product.back_in_stock"),
        steps: &[
            st(
                "restock alert",
                "It is back",
                "Hi {{contact.first_name}},\n\nThe item you were waiting for is back in stock. It usually goes quickly: {{business.website}}\n\n— {{sender.name}}",
                0,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    SeedTemplate {
        code: "MKT-26",
        name: "Discovery no-response",
        category: "Agency",
        description: "Three touches after a discovery call that went quiet.",
        goal: "a next meeting",
        min_rank: 2,
        trigger_event: Some("meeting.discovery"),
        steps: &[
            st(
                "recap",
                "Recap and next step",
                "Hi {{contact.first_name}},\n\nThanks for the call. The two things you named were speed and reporting — here is what I would do about each.\n\n— {{sender.name}}",
                1,
            ),
            st(
                "one question",
                "Did the priority change?",
                "Hi {{contact.first_name}},\n\nDid the priority change on your side? If it did, tell me and I will stop nudging.\n\n— {{sender.name}}",
                4,
            ),
            st(
                "close the loop",
                "Closing the loop",
                "Hi {{contact.first_name}},\n\nI will close the loop here. If it comes back, reply to this email and I will pick it up.\n\n— {{sender.name}}",
                10,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
    // ── rank 3 ────────────────────────────────────────────────────────────────────────────────
    SeedTemplate {
        code: "MKT-27",
        name: "Quarterly check-in",
        category: "Generic",
        description: "A quarterly note that keeps a quiet account warm without a pitch.",
        goal: "an ongoing relationship",
        min_rank: 3,
        trigger_event: None,
        steps: &[
            st(
                "quarterly check-in",
                "Quick check-in",
                "Hi {{contact.first_name}},\n\nNo pitch — just checking the year is going the way you wanted. If something is stuck, I am happy to be a second pair of eyes.\n\n— {{sender.name}}",
                0,
            ),
        ],
        stop_conditions: STOP,
        variants: VARIANTS_BASE,
        learnings: LEARNINGS_BASE,
    },
];

/// Insert the five base category rows and the eight vertical pack rows when the workspace has none.
/// Idempotent: a row that already exists (same lower(name)) is left exactly as the operator left it,
/// including a plan rank they changed. A vertical pack row is seeded at `PACK_DEFAULT_RANK`.
pub async fn seed_categories(conn: &mut PgConnection, tenant_id: Uuid) -> Result<(), sqlx::Error> {
    let base = CATEGORIES.iter().map(|n| (*n, 0i32, 0i32)).chain(
        VERTICAL_PACKS
            .iter()
            .enumerate()
            .map(|(i, n)| (*n, CATEGORIES.len() as i32 + i as i32, PACK_DEFAULT_RANK)),
    );
    for (name, position, rank) in base {
        sqlx::query(
            "INSERT INTO template_categories (tenant_id, name, position, min_plan_rank)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT DO NOTHING",
        )
        .bind(tenant_id)
        .bind(name)
        .bind(position)
        .bind(rank)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Insert the 27 catalogue rows when the workspace has none. Idempotent (per-code unique index), and
/// it never overwrites an operator's edit: a code that already exists is left exactly as it is.
pub async fn seed_catalogue(conn: &mut PgConnection, tenant_id: Uuid) -> Result<u64, sqlx::Error> {
    seed_categories(&mut *conn, tenant_id).await?;
    let mut added = 0u64;
    for t in TEMPLATES.iter().chain(PACK_TEMPLATES.iter()) {
        let category_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM template_categories WHERE tenant_id = $1 AND lower(name) = lower($2)",
        )
        .bind(tenant_id)
        .bind(t.category)
        .fetch_optional(&mut *conn)
        .await?;

        let steps: Vec<serde_json::Value> = t
            .steps
            .iter()
            .map(|s| {
                serde_json::json!({
                    "purpose": s.purpose,
                    "channel": s.channel,
                    "subject": s.subject,
                    "body": s.body,
                    "delay_days": s.delay_days,
                })
            })
            .collect();
        let audience =
            serde_json::json!({"all": true, "rule": "anyone this sequence is relevant to"});

        let res = sqlx::query(
            "INSERT INTO campaign_templates
                (tenant_id, code, name, category_id, description, goal, audience_rule, steps,
                 stop_conditions, variants, learnings, min_plan, min_plan_rank, trigger_event, status)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,'draft')
             ON CONFLICT (tenant_id, code) DO NOTHING",
        )
        .bind(tenant_id)
        .bind(t.code)
        .bind(t.name)
        .bind(category_id)
        .bind(t.description)
        .bind(t.goal)
        .bind(audience)
        .bind(serde_json::Value::Array(steps))
        .bind(serde_json::json!(t.stop_conditions))
        .bind(serde_json::json!(t.variants))
        .bind(serde_json::json!(t.learnings))
        .bind(crate::templates::gate::plan_label(t.min_rank))
        .bind(t.min_rank)
        .bind(t.trigger_event)
        .execute(&mut *conn)
        .await?;
        added += res.rows_affected();
    }
    Ok(added)
}

/// The tenant's plan slug on a caller's own connection (the sign-up transaction cannot take a pool
/// checkout: its writes must commit or roll back with the mint).
pub async fn plan_slug_for_conn(
    conn: &mut PgConnection,
    tenant_id: Uuid,
) -> Result<String, sqlx::Error> {
    let slug: Option<String> = sqlx::query_scalar(
        "SELECT p.slug FROM tenant_plans tp JOIN plans p ON p.id = tp.plan_id
          WHERE tp.tenant_id = $1 AND tp.status IN ('active', 'trialing') LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(slug.unwrap_or_else(|| "free".to_string()))
}

/// Seed the catalogue AND install the plan's templates as drafts — the sign-up leg ("a new account
/// starts with its plan's drafts"). Never activates anything.
pub async fn seed_workspace(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    created_by: Option<Uuid>,
) -> Result<u64, sqlx::Error> {
    seed_catalogue(&mut *conn, tenant_id).await?;
    let plan = plan_slug_for_conn(&mut *conn, tenant_id).await?;
    install_for_plan(&mut *conn, tenant_id, &plan, created_by).await
}

/// Install every template this plan may use as a DRAFT campaign — the "a new account starts with its
/// plan's drafts" leg. Never activates anything; never installs the same code twice.
pub async fn install_for_plan(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    plan_slug: &str,
    created_by: Option<Uuid>,
) -> Result<u64, sqlx::Error> {
    let rank = crate::templates::gate::rank_of_plan(plan_slug);
    let (max_sequences, _) = crate::templates::gate::capacity_of_plan(plan_slug);
    if max_sequences <= 0 {
        return Ok(0);
    }

    // The base library (MKT-*) is what a new account starts with as drafts. A VERTICAL PACK
    // (HVAC-*, PLUMB-* …) is always chosen by the person, never installed for them.
    let codes: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT t.code, t.trigger_event
           FROM campaign_templates t
          WHERE t.tenant_id = $1 AND t.min_plan_rank <= $2 AND t.code LIKE 'MKT-%'
          ORDER BY t.code",
    )
    .bind(tenant_id)
    .bind(rank)
    .fetch_all(&mut *conn)
    .await?;

    let mut installed = 0u64;
    let mut used: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM email_campaigns
          WHERE tenant_id = $1 AND status NOT IN ('paused', 'archived')",
    )
    .bind(tenant_id)
    .fetch_one(&mut *conn)
    .await?;

    for (code, trigger_event) in codes {
        if used >= max_sequences as i64 {
            break;
        }
        let already: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM email_campaigns WHERE tenant_id = $1 AND template_code = $2)",
        )
        .bind(tenant_id)
        .bind(&code)
        .fetch_one(&mut *conn)
        .await?;
        if already {
            continue;
        }
        if install_one(
            &mut *conn,
            tenant_id,
            &code,
            trigger_event.as_deref(),
            created_by,
        )
        .await?
        {
            installed += 1;
            used += 1;
        }
    }
    Ok(installed)
}

/// Install ONE template by code, creating its draft campaign and steps. Returns `true` when a campaign
/// was created. The caller has already checked the plan and the capacity.
pub async fn install_one(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    code: &str,
    trigger_event: Option<&str>,
    created_by: Option<Uuid>,
) -> Result<bool, sqlx::Error> {
    let row: Option<(Uuid, String, String, serde_json::Value)> = sqlx::query_as(
        "SELECT id, name, description, steps FROM campaign_templates
          WHERE tenant_id = $1 AND code = $2",
    )
    .bind(tenant_id)
    .bind(code)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((template_id, name, description, steps)) = row else {
        return Ok(false);
    };

    let campaign_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO email_campaigns
            (id, tenant_id, name, description, status, created_by, template_code, trigger_event)
         VALUES ($1, $2, $3, $4, 'draft', $5, $6, $7)",
    )
    .bind(campaign_id)
    .bind(tenant_id)
    .bind(&name)
    .bind(&description)
    .bind(created_by)
    .bind(code)
    .bind(trigger_event)
    .execute(&mut *conn)
    .await?;

    if let Some(list) = steps.as_array() {
        for (i, step) in list.iter().enumerate() {
            let subject = step.get("subject").and_then(|v| v.as_str()).unwrap_or("");
            let body = step.get("body").and_then(|v| v.as_str()).unwrap_or("");
            let delay = step.get("delay_days").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let purpose = step.get("purpose").and_then(|v| v.as_str());
            // Every step stored before the channel existed has none: it is an email.
            let channel = match step.get("channel").and_then(|v| v.as_str()) {
                Some("sms") => "sms",
                _ => "email",
            };
            sqlx::query(
                "INSERT INTO email_campaign_steps
                    (id, campaign_id, step_order, template_name, channel, subject, body, delay_days, purpose)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)",
            )
            .bind(Uuid::new_v4())
            .bind(campaign_id)
            .bind(i as i32 + 1)
            .bind(format!("{}-step{}", code, i + 1))
            .bind(channel)
            .bind(subject)
            .bind(body)
            .bind(delay)
            .bind(purpose)
            .execute(&mut *conn)
            .await?;
        }
    }

    sqlx::query(
        "UPDATE campaign_templates
            SET status = 'installed', installed_campaign_id = $3, updated_at = now()
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id)
    .bind(template_id)
    .bind(campaign_id)
    .execute(&mut *conn)
    .await?;

    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filed_tokens(s: &SeedStep) -> Vec<String> {
        let mut v = crate::merge_tokens::tokens_in(s.subject);
        v.extend(crate::merge_tokens::tokens_in(s.body));
        v
    }

    /// Every token a seeded step may name must be one the campaign renderer actually fills:
    /// a catalogue token in one of the four groups `build_vars` supplies at send time.
    fn renderer_fills(token: &str) -> bool {
        let in_catalogue = crate::merge_tokens::CATALOG
            .iter()
            .any(|d| d.token == token);
        let bound = token.starts_with("contact.")
            || token.starts_with("business.")
            || token.starts_with("sender.")
            || token.starts_with("app.");
        in_catalogue && bound
    }

    #[test]
    fn every_seeded_step_uses_only_fields_the_renderer_fills() {
        let mut checked = 0usize;
        for t in TEMPLATES.iter().chain(PACK_TEMPLATES.iter()) {
            for (i, s) in t.steps.iter().enumerate() {
                assert!(
                    s.channel == "email" || s.channel == "sms",
                    "{} step {} has channel {:?}",
                    t.code,
                    i + 1,
                    s.channel
                );
                if s.channel == "sms" {
                    assert!(
                        s.subject.is_empty(),
                        "{} step {} is an SMS step and must carry no subject",
                        t.code,
                        i + 1
                    );
                    assert!(
                        s.body.chars().count() <= 480,
                        "{} step {} is an SMS step over 480 characters",
                        t.code,
                        i + 1
                    );
                } else {
                    assert!(
                        !s.subject.trim().is_empty(),
                        "{} step {} is an email step with no subject",
                        t.code,
                        i + 1
                    );
                }
                for tok in filed_tokens(s) {
                    assert!(
                        renderer_fills(&tok),
                        "{} step {} names {{{{{tok}}}}} — not a merge field the campaign renderer fills",
                        t.code,
                        i + 1
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 100, "only {checked} merge fields were walked");
    }

    #[test]
    fn the_phantom_link_tokens_are_gone_from_every_seed() {
        for bad in [
            "listing_link",
            "booking_link",
            "billing_link",
            "cart_link",
            "shop_link",
            "product_link",
            "review_link",
        ] {
            for t in TEMPLATES.iter().chain(PACK_TEMPLATES.iter()) {
                for (i, s) in t.steps.iter().enumerate() {
                    assert!(
                        !filed_tokens(s).iter().any(|tok| tok == bad),
                        "{} step {} still names {{{{{bad}}}}}",
                        t.code,
                        i + 1
                    );
                }
            }
        }
    }

    #[test]
    fn the_base_library_has_sms_steps_and_the_library_has_the_eight_vertical_packs() {
        let base_sms: usize = TEMPLATES
            .iter()
            .flat_map(|t| t.steps.iter())
            .filter(|s| s.channel == "sms")
            .count();
        assert!(
            base_sms >= 4,
            "only {base_sms} SMS steps in the base library"
        );

        assert_eq!(VERTICAL_PACKS.len(), 8);
        assert_eq!(VERTICAL_PACKS[0], "HVAC");
        assert_eq!(VERTICAL_PACKS[1], "Plumbing");
        for pack in VERTICAL_PACKS {
            let n = PACK_TEMPLATES.iter().filter(|t| t.category == pack).count();
            assert_eq!(n, 8, "pack {pack} has {n} templates, expected 8");
        }
        assert_eq!(PACK_TEMPLATES.len(), 64);
        // Every pack template is a draft at the pack's default rank and is event-triggered.
        for t in PACK_TEMPLATES {
            assert_eq!(t.min_rank, PACK_DEFAULT_RANK);
            assert!(t.trigger_event.is_some(), "{} has no trigger event", t.code);
        }
        // Each pack carries at least one SMS step per vertical — the pack covers email and SMS.
        for pack in VERTICAL_PACKS {
            let sms: usize = PACK_TEMPLATES
                .iter()
                .filter(|t| t.category == pack)
                .flat_map(|t| t.steps.iter())
                .filter(|s| s.channel == "sms")
                .count();
            assert!(sms >= 8, "pack {pack} has only {sms} SMS steps");
        }
    }

    #[test]
    fn no_vertical_pack_is_auto_installed_for_a_new_account() {
        // install_for_plan's query filters `t.code LIKE 'MKT-%'`; this is the code-level guard that
        // the pack codes never start with MKT-.
        for t in PACK_TEMPLATES {
            assert!(
                !t.code.starts_with("MKT-"),
                "{} would be auto-installed at sign-up",
                t.code
            );
        }
    }
}
