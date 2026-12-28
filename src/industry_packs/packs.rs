//! The industry-pack definitions (kanban t_57952d51).
//!
//! A pack is a trade's starting kit: ONE pipeline (with its own stages), tags, a service list
//! WITHOUT prices, ready-made emails (saved as DRAFT campaigns) and DRAFT automations. Loading one
//! never overwrites, never invents a price and never sends a message.
//!
//! The three shipped first are COURIER, DENTAL and MOVING (David, 2026-12-28). Each carries its own
//! version: `industry_pack_loads` records the version a workspace loaded, so a later edit to a pack
//! definition here never reaches an account that already loaded it.
//!
//! COPY RULE: no legal, medical or results promises, and every fact the workspace has to supply is a
//! clear `[AMBER: …]` placeholder (the same marker the template library uses for an unwritten field).

pub struct PackStage {
    pub name: &'static str,
    pub probability: i32,
    pub is_won: bool,
    pub is_lost: bool,
}

pub struct PackPipeline {
    pub name: &'static str,
    pub description: &'static str,
    pub stages: &'static [PackStage],
}

pub struct PackTag {
    pub name: &'static str,
    pub color: &'static str,
    pub description: &'static str,
}

pub struct PackEmailStep {
    pub delay_days: i32,
    pub subject: &'static str,
    pub body: &'static str,
}

pub struct PackEmail {
    pub name: &'static str,
    pub description: &'static str,
    pub steps: &'static [PackEmailStep],
}

pub struct PackAutoStep {
    pub anchor: &'static str,
    pub offset_minutes: i64,
    pub role: &'static str,
    pub subject: &'static str,
    pub body: &'static str,
}

pub struct PackAutomation {
    pub key: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub preset_key: &'static str,
    pub trigger_type: &'static str,
    pub group: &'static str,
    pub counts_toward_cap: bool,
    pub stop_rules: &'static [&'static str],
    pub send_schedule_text: &'static str,
    pub steps: &'static [PackAutoStep],
}

pub struct Pack {
    pub code: &'static str,
    pub name: &'static str,
    pub version: i32,
    pub description: &'static str,
    pub pipeline: PackPipeline,
    pub tags: &'static [PackTag],
    pub services: &'static [&'static str],
    pub emails: &'static [PackEmail],
    pub automations: &'static [PackAutomation],
}

const PACKS: &[Pack] = &[COURIER, DENTAL, MOVING];

/// Look a pack up by its code (trimmed, case-insensitive).
pub fn get(code: &str) -> Option<&'static Pack> {
    let want = code.trim().to_ascii_lowercase();
    PACKS.iter().find(|p| p.code == want)
}

pub fn all() -> &'static [Pack] {
    PACKS
}

const COURIER: Pack = Pack {
    code: "courier",
    name: "Courier",
    version: 1,
    description: "For courier and delivery businesses: one job pipeline from enquiry to delivered, delivery tags, a service list without prices, and draft emails and automations.",
    pipeline: PackPipeline {
        name: "Courier Delivery Pipeline",
        description: "Courier jobs from first enquiry to delivered. Added by the Courier industry pack — rename it or its stages freely.",
        stages: &[
            PackStage { name: "New Enquiry", probability: 10, is_won: false, is_lost: false },
            PackStage { name: "Rate Sent", probability: 30, is_won: false, is_lost: false },
            PackStage { name: "Rate Accepted", probability: 55, is_won: false, is_lost: false },
            PackStage { name: "Pickup Booked", probability: 75, is_won: false, is_lost: false },
            PackStage { name: "In Transit", probability: 90, is_won: false, is_lost: false },
            PackStage { name: "Delivered", probability: 100, is_won: true, is_lost: false },
            PackStage { name: "Lost", probability: 0, is_won: false, is_lost: true },
        ],
    },
    tags: &[
        PackTag { name: "Same-day", color: "#0ea5e9", description: "Needs collection and delivery today." },
        PackTag { name: "Scheduled run", color: "#6366f1", description: "A regular or booked run." },
        PackTag { name: "Business account", color: "#10b981", description: "A business that books deliveries on account." },
        PackTag { name: "One-off pickup", color: "#f59e0b", description: "A single collection, not a standing arrangement." },
        PackTag { name: "Awaiting quote", color: "#94a3b8", description: "Details received, rate not sent yet." },
    ],
    services: &[
        "Same-day delivery",
        "Scheduled daily run",
        "Overnight delivery",
        "Pallet or bulk delivery",
        "Return collection",
    ],
    emails: &[
        PackEmail {
            name: "New courier enquiry — reply and qualify",
            description: "Draft email: reply to a new courier enquiry and ask for the details needed to quote. Nothing sends until you turn it on.",
            steps: &[
                PackEmailStep {
                    delay_days: 0,
                    subject: "Thanks for your courier enquiry",
                    body: "Hi {{contact.first_name}},\n\nThank you for getting in touch with {{business.name}}. To prepare a quote, could you confirm:\n- what needs to be collected and where\n- where it is going\n- when it needs to arrive\n\nWe cover [AMBER: your service area]. Our usual pickup cut-off is [AMBER: your pickup cut-off time].\n\nReply to this email or call {{business.phone}}.\n\n— {{sender.name}}",
                },
                PackEmailStep {
                    delay_days: 2,
                    subject: "Following up on your delivery request",
                    body: "Hi {{contact.first_name}},\n\nJust checking whether you still need this delivery. If you have the pickup and delivery addresses ready, reply here and we will take the next step.\n\nWe cover [AMBER: your service area].\n\n— {{sender.name}}",
                },
            ],
        },
        PackEmail {
            name: "Pickup arranged — confirmation and reminder",
            description: "Draft email: confirm a booked pickup and remind the customer the day before.",
            steps: &[
                PackEmailStep {
                    delay_days: 0,
                    subject: "Your pickup is arranged",
                    body: "Hi {{contact.first_name}},\n\nYour pickup with {{business.name}} is arranged. Please have the parcels ready at [AMBER: your pickup window] and check that the address and contact number on this booking are correct. Reply if anything needs to change.\n\n— {{sender.name}}",
                },
                PackEmailStep {
                    delay_days: 1,
                    subject: "Pickup day reminder",
                    body: "Hi {{contact.first_name}},\n\nA reminder that your pickup with {{business.name}} is arranged for today. Please have the items ready and the delivery details to hand.\n\n— {{sender.name}}",
                },
            ],
        },
        PackEmail {
            name: "Delivery complete — thank you and review",
            description: "Draft email: check the delivery arrived as expected, then invite a review.",
            steps: &[
                PackEmailStep {
                    delay_days: 1,
                    subject: "Your delivery is complete",
                    body: "Hi {{contact.first_name}},\n\nYour delivery with {{business.name}} is marked as delivered. If anything was not as expected, reply to this email and we will look into it.\n\n— {{sender.name}}",
                },
                PackEmailStep {
                    delay_days: 5,
                    subject: "A quick review of {{business.name}}?",
                    body: "Hi {{contact.first_name}},\n\nIf you have a moment, a short review of {{business.name}} helps other customers decide. You can leave one here: {{business.review_link}}\n\n— {{sender.name}}",
                },
            ],
        },
    ],
    automations: &[
        PackAutomation {
            key: "new-enquiry",
            name: "New courier enquiry follow-up",
            description: "Ready-made and turned OFF: reply when a new enquiry arrives, then follow up once. Nothing is sent until you turn it on.",
            preset_key: "new-lead-follow-up",
            trigger_type: "contact.created",
            group: "sales",
            counts_toward_cap: true,
            stop_rules: &["reply", "booking", "purchase"],
            send_schedule_text: "Right away, then 2 days later",
            steps: &[
                PackAutoStep {
                    anchor: "trigger",
                    offset_minutes: 0,
                    role: "reply",
                    subject: "Thanks for your courier enquiry, {{contact.first_name}}",
                    body: "Hi {{contact.first_name}},\n\nThank you for getting in touch with {{business.name}}. Could you reply with the pickup address, the delivery address and when it needs to arrive? We cover [AMBER: your service area].\n\n— {{sender.name}}",
                },
                PackAutoStep {
                    anchor: "trigger",
                    offset_minutes: 2880,
                    role: "follow_up",
                    subject: "Following up on your courier enquiry",
                    body: "Hi {{contact.first_name}},\n\nJust following up on your delivery request. If you still need it, reply with the pickup and delivery details and we will take the next step.\n\n— {{sender.name}}",
                },
            ],
        },
        PackAutomation {
            key: "appointment-reminder",
            name: "Pickup reminder (24 hours and 2 hours before)",
            description: "Ready-made and turned OFF: remind the customer the day before and two hours before a booked pickup or appointment.",
            preset_key: "appointment-reminder",
            trigger_type: "AppointmentBooked",
            group: "service",
            counts_toward_cap: false,
            stop_rules: &["appointment_canceled", "appointment_rescheduled"],
            send_schedule_text: "24 hours and 2 hours before the booked pickup",
            steps: &[
                PackAutoStep {
                    anchor: "appointment",
                    offset_minutes: -1440,
                    role: "reminder",
                    subject: "Your pickup with {{business.name}} is tomorrow",
                    body: "Hi {{contact.first_name}},\n\nThis is a reminder of your pickup with {{business.name}} tomorrow. Please have the parcels ready at [AMBER: your pickup window]. Reply if the time needs to change.\n\n— {{sender.name}}",
                },
                PackAutoStep {
                    anchor: "appointment",
                    offset_minutes: -120,
                    role: "reminder",
                    subject: "Your pickup is in 2 hours",
                    body: "Hi {{contact.first_name}},\n\nA reminder that your pickup with {{business.name}} is in 2 hours. Please have the items ready and the delivery details to hand.\n\n— {{sender.name}}",
                },
            ],
        },
        PackAutomation {
            key: "after-sale",
            name: "After-delivery check-in",
            description: "Ready-made and turned OFF: thank the customer the day after a delivery and check in a week later.",
            preset_key: "after-sale-follow-up",
            trigger_type: "PurchaseMade",
            group: "ongoing",
            counts_toward_cap: true,
            stop_rules: &["refund", "support_ticket_opened"],
            send_schedule_text: "1 day then 7 days after the purchase",
            steps: &[
                PackAutoStep {
                    anchor: "trigger",
                    offset_minutes: 1440,
                    role: "thank_you",
                    subject: "Thank you from {{business.name}}",
                    body: "Hi {{contact.first_name}},\n\nThank you for using {{business.name}}. If anything about the delivery was not as expected, reply to this email and we will look into it.\n\n— {{sender.name}}",
                },
                PackAutoStep {
                    anchor: "trigger",
                    offset_minutes: 10080,
                    role: "check_in",
                    subject: "Checking in after your delivery",
                    body: "Hi {{contact.first_name}},\n\nOne week on — is there anything else you need from {{business.name}}? You can reach us at {{business.phone}} or reply to this email.\n\n— {{sender.name}}",
                },
            ],
        },
    ],
};

const DENTAL: Pack = Pack {
    code: "dental",
    name: "Dental",
    version: 1,
    description: "For dental practices: one patient pipeline from enquiry to attended, practice tags, a service list without prices, and draft emails and automations.",
    pipeline: PackPipeline {
        name: "Dental Patient Pipeline",
        description: "Patient enquiries from first contact to attended. Added by the Dental industry pack — rename it or its stages freely.",
        stages: &[
            PackStage { name: "New Enquiry", probability: 10, is_won: false, is_lost: false },
            PackStage { name: "Consultation Booked", probability: 30, is_won: false, is_lost: false },
            PackStage { name: "Consultation Done", probability: 55, is_won: false, is_lost: false },
            PackStage { name: "Treatment Plan Sent", probability: 70, is_won: false, is_lost: false },
            PackStage { name: "Treatment Booked", probability: 85, is_won: false, is_lost: false },
            PackStage { name: "Attended", probability: 100, is_won: true, is_lost: false },
            PackStage { name: "Lost", probability: 0, is_won: false, is_lost: true },
        ],
    },
    tags: &[
        PackTag { name: "New patient", color: "#0ea5e9", description: "Has not been seen at the practice before." },
        PackTag { name: "Recall due", color: "#6366f1", description: "Due for a routine check-up or hygiene visit." },
        PackTag { name: "Treatment plan open", color: "#10b981", description: "A treatment plan has been sent and is being considered." },
        PackTag { name: "Insurance", color: "#f59e0b", description: "The patient is using dental insurance." },
        PackTag { name: "Unpaid balance", color: "#ef4444", description: "An invoice or balance is still open." },
    ],
    services: &[
        "New patient check-up",
        "Routine check-up",
        "Hygiene visit",
        "Emergency appointment",
        "Treatment consultation",
    ],
    emails: &[
        PackEmail {
            name: "New patient enquiry — reply and book",
            description: "Draft email: reply to a new patient enquiry and invite them to book. Nothing sends until you turn it on.",
            steps: &[
                PackEmailStep {
                    delay_days: 0,
                    subject: "Thanks for contacting {{business.name}}",
                    body: "Hi {{contact.first_name}},\n\nThank you for getting in touch with {{business.name}}. To arrange an appointment, reply with a time that suits you or call us on {{business.phone}}. Our opening hours are [AMBER: your opening hours] and we are at [AMBER: your practice address].\n\nIf this is urgent, please call the practice directly.\n\n— {{sender.name}}",
                },
                PackEmailStep {
                    delay_days: 2,
                    subject: "Following up on your appointment enquiry",
                    body: "Hi {{contact.first_name}},\n\nJust following up on your enquiry with {{business.name}}. If you would like to book, reply with a time that works for you and we will confirm it with the practice.\n\n— {{sender.name}}",
                },
            ],
        },
        PackEmail {
            name: "Appointment confirmation and reminder",
            description: "Draft email: confirm a booked appointment and remind the patient the day before.",
            steps: &[
                PackEmailStep {
                    delay_days: 0,
                    subject: "Your appointment at {{business.name}}",
                    body: "Hi {{contact.first_name}},\n\nYour appointment at {{business.name}} is booked. Please arrive at [AMBER: your practice address] at the agreed time. Our opening hours are [AMBER: your opening hours]. Reply if you need to change the appointment.\n\n— {{sender.name}}",
                },
                PackEmailStep {
                    delay_days: 1,
                    subject: "Appointment reminder — {{business.name}}",
                    body: "Hi {{contact.first_name}},\n\nA reminder of your appointment at {{business.name}} tomorrow. If you need to change it, please call the practice on {{business.phone}}.\n\n— {{sender.name}}",
                },
            ],
        },
        PackEmail {
            name: "After your visit — thank you and review",
            description: "Draft email: thank the patient after a visit and invite a review.",
            steps: &[
                PackEmailStep {
                    delay_days: 1,
                    subject: "Thank you for visiting {{business.name}}",
                    body: "Hi {{contact.first_name}},\n\nThank you for visiting {{business.name}}. If you have a question about your visit or your next appointment, reply to this email or call {{business.phone}}.\n\n— {{sender.name}}",
                },
                PackEmailStep {
                    delay_days: 5,
                    subject: "A short review of {{business.name}}?",
                    body: "Hi {{contact.first_name}},\n\nIf you have a moment, a short review of {{business.name}} helps other patients decide. You can leave one here: {{business.review_link}}\n\n— {{sender.name}}",
                },
            ],
        },
    ],
    automations: &[
        PackAutomation {
            key: "new-enquiry",
            name: "New dental enquiry follow-up",
            description: "Ready-made and turned OFF: reply when a new enquiry arrives, then follow up once. Nothing is sent until you turn it on.",
            preset_key: "new-lead-follow-up",
            trigger_type: "contact.created",
            group: "sales",
            counts_toward_cap: true,
            stop_rules: &["reply", "booking", "purchase"],
            send_schedule_text: "Right away, then 2 days later",
            steps: &[
                PackAutoStep {
                    anchor: "trigger",
                    offset_minutes: 0,
                    role: "reply",
                    subject: "Thanks for contacting {{business.name}}, {{contact.first_name}}",
                    body: "Hi {{contact.first_name}},\n\nThank you for getting in touch with {{business.name}}. Reply with a time that suits you or call us on {{business.phone}} and we will help you book. Our opening hours are [AMBER: your opening hours].\n\nIf this is urgent, please call the practice directly.\n\n— {{sender.name}}",
                },
                PackAutoStep {
                    anchor: "trigger",
                    offset_minutes: 2880,
                    role: "follow_up",
                    subject: "Following up on your enquiry",
                    body: "Hi {{contact.first_name}},\n\nJust following up on your enquiry with {{business.name}}. If you would like to book an appointment, reply with a time that works for you.\n\n— {{sender.name}}",
                },
            ],
        },
        PackAutomation {
            key: "appointment-reminder",
            name: "Dental appointment reminder (24 hours and 2 hours before)",
            description: "Ready-made and turned OFF: remind the patient the day before and two hours before a booked appointment.",
            preset_key: "appointment-reminder",
            trigger_type: "AppointmentBooked",
            group: "service",
            counts_toward_cap: false,
            stop_rules: &["appointment_canceled", "appointment_rescheduled"],
            send_schedule_text: "24 hours and 2 hours before the appointment",
            steps: &[
                PackAutoStep {
                    anchor: "appointment",
                    offset_minutes: -1440,
                    role: "reminder",
                    subject: "Your appointment at {{business.name}} is tomorrow",
                    body: "Hi {{contact.first_name}},\n\nThis is a reminder of your appointment at {{business.name}} tomorrow. If you need to change it, please call the practice on {{business.phone}}.\n\n— {{sender.name}}",
                },
                PackAutoStep {
                    anchor: "appointment",
                    offset_minutes: -120,
                    role: "reminder",
                    subject: "Your appointment is in 2 hours",
                    body: "Hi {{contact.first_name}},\n\nA reminder that your appointment at {{business.name}} is in 2 hours. Please arrive at [AMBER: your practice address].\n\n— {{sender.name}}",
                },
            ],
        },
        PackAutomation {
            key: "after-sale",
            name: "After-visit check-in",
            description: "Ready-made and turned OFF: thank the patient the day after a visit and check in a week later.",
            preset_key: "after-sale-follow-up",
            trigger_type: "PurchaseMade",
            group: "ongoing",
            counts_toward_cap: true,
            stop_rules: &["refund", "support_ticket_opened"],
            send_schedule_text: "1 day then 7 days after the visit",
            steps: &[
                PackAutoStep {
                    anchor: "trigger",
                    offset_minutes: 1440,
                    role: "thank_you",
                    subject: "Thank you for visiting {{business.name}}",
                    body: "Hi {{contact.first_name}},\n\nThank you for visiting {{business.name}}. If you have a question about your visit, reply to this email or call {{business.phone}}.\n\n— {{sender.name}}",
                },
                PackAutoStep {
                    anchor: "trigger",
                    offset_minutes: 10080,
                    role: "check_in",
                    subject: "Checking in from {{business.name}}",
                    body: "Hi {{contact.first_name}},\n\nOne week on — if there is anything you need or any question about your next appointment, reply to this email or call {{business.phone}}.\n\n— {{sender.name}}",
                },
            ],
        },
    ],
};

const MOVING: Pack = Pack {
    code: "moving",
    name: "Moving",
    version: 1,
    description: "For moving companies: one job pipeline from enquiry to moved, move tags, a service list without prices, and draft emails and automations.",
    pipeline: PackPipeline {
        name: "Moving Jobs Pipeline",
        description: "Moves from first enquiry to completion. Added by the Moving industry pack — rename it or its stages freely.",
        stages: &[
            PackStage { name: "New Enquiry", probability: 10, is_won: false, is_lost: false },
            PackStage { name: "Survey Booked", probability: 30, is_won: false, is_lost: false },
            PackStage { name: "Quote Sent", probability: 55, is_won: false, is_lost: false },
            PackStage { name: "Move Booked", probability: 80, is_won: false, is_lost: false },
            PackStage { name: "Moved", probability: 100, is_won: true, is_lost: false },
            PackStage { name: "Lost", probability: 0, is_won: false, is_lost: true },
        ],
    },
    tags: &[
        PackTag { name: "Local move", color: "#0ea5e9", description: "A move within the local area." },
        PackTag { name: "Long-distance move", color: "#6366f1", description: "A move to another city or region." },
        PackTag { name: "Packing needed", color: "#10b981", description: "The customer would like packing included." },
        PackTag { name: "Survey booked", color: "#f59e0b", description: "A survey or site visit is arranged." },
        PackTag { name: "Deposit received", color: "#22c55e", description: "A booking deposit has been received." },
    ],
    services: &[
        "Local move",
        "Long-distance move",
        "Packing service",
        "Furniture assembly",
        "Storage in transit",
    ],
    emails: &[
        PackEmail {
            name: "New moving enquiry — reply and qualify",
            description: "Draft email: reply to a new moving enquiry and ask for the details needed to quote. Nothing sends until you turn it on.",
            steps: &[
                PackEmailStep {
                    delay_days: 0,
                    subject: "Thanks for your moving enquiry",
                    body: "Hi {{contact.first_name}},\n\nThank you for getting in touch with {{business.name}}. To prepare a quote, could you confirm:\n- the pickup address and the destination\n- the move date you have in mind\n- how many rooms or how much is moving\n\nWe cover [AMBER: your service area]. Our usual booking lead time is [AMBER: your booking lead time].\n\nReply to this email or call {{business.phone}}.\n\n— {{sender.name}}",
                },
                PackEmailStep {
                    delay_days: 2,
                    subject: "Following up on your move",
                    body: "Hi {{contact.first_name}},\n\nJust checking whether you still need a quote for your move. If you have the addresses and dates ready, reply here and we will take the next step.\n\nWe cover [AMBER: your service area].\n\n— {{sender.name}}",
                },
            ],
        },
        PackEmail {
            name: "Move booked — confirmation and reminder",
            description: "Draft email: confirm a booked survey or move and remind the customer the day before.",
            steps: &[
                PackEmailStep {
                    delay_days: 0,
                    subject: "Your booking with {{business.name}} is confirmed",
                    body: "Hi {{contact.first_name}},\n\nYour booking with {{business.name}} is confirmed. Please check that the addresses and the time on this booking are correct. Reply if anything needs to change.\n\nWe are at [AMBER: your business address] and reachable on {{business.phone}}.\n\n— {{sender.name}}",
                },
                PackEmailStep {
                    delay_days: 1,
                    subject: "Reminder about your booking with {{business.name}}",
                    body: "Hi {{contact.first_name}},\n\nA reminder about your booking with {{business.name}} tomorrow. If the time or the details need to change, reply to this email or call {{business.phone}}.\n\n— {{sender.name}}",
                },
            ],
        },
        PackEmail {
            name: "Move complete — thank you and review",
            description: "Draft email: check the move went as arranged, then invite a review.",
            steps: &[
                PackEmailStep {
                    delay_days: 1,
                    subject: "Your move with {{business.name}} is complete",
                    body: "Hi {{contact.first_name}},\n\nYour move with {{business.name}} is complete. If anything was not as arranged, reply to this email and we will look into it.\n\n— {{sender.name}}",
                },
                PackEmailStep {
                    delay_days: 5,
                    subject: "A quick review of {{business.name}}?",
                    body: "Hi {{contact.first_name}},\n\nIf you have a moment, a short review of {{business.name}} helps other customers decide. You can leave one here: {{business.review_link}}\n\n— {{sender.name}}",
                },
            ],
        },
    ],
    automations: &[
        PackAutomation {
            key: "new-enquiry",
            name: "New moving enquiry follow-up",
            description: "Ready-made and turned OFF: reply when a new enquiry arrives, then follow up once. Nothing is sent until you turn it on.",
            preset_key: "new-lead-follow-up",
            trigger_type: "contact.created",
            group: "sales",
            counts_toward_cap: true,
            stop_rules: &["reply", "booking", "purchase"],
            send_schedule_text: "Right away, then 2 days later",
            steps: &[
                PackAutoStep {
                    anchor: "trigger",
                    offset_minutes: 0,
                    role: "reply",
                    subject: "Thanks for your moving enquiry, {{contact.first_name}}",
                    body: "Hi {{contact.first_name}},\n\nThank you for getting in touch with {{business.name}}. Could you reply with the pickup address, the destination and your move date? We cover [AMBER: your service area].\n\n— {{sender.name}}",
                },
                PackAutoStep {
                    anchor: "trigger",
                    offset_minutes: 2880,
                    role: "follow_up",
                    subject: "Following up on your move",
                    body: "Hi {{contact.first_name}},\n\nJust following up on your moving enquiry. If you still need a quote, reply with the addresses and dates and we will take the next step.\n\n— {{sender.name}}",
                },
            ],
        },
        PackAutomation {
            key: "appointment-reminder",
            name: "Survey and move reminder (24 hours and 2 hours before)",
            description: "Ready-made and turned OFF: remind the customer the day before and two hours before a booked survey or move.",
            preset_key: "appointment-reminder",
            trigger_type: "AppointmentBooked",
            group: "service",
            counts_toward_cap: false,
            stop_rules: &["appointment_canceled", "appointment_rescheduled"],
            send_schedule_text: "24 hours and 2 hours before the booking",
            steps: &[
                PackAutoStep {
                    anchor: "appointment",
                    offset_minutes: -1440,
                    role: "reminder",
                    subject: "Your booking with {{business.name}} is tomorrow",
                    body: "Hi {{contact.first_name}},\n\nThis is a reminder of your booking with {{business.name}} tomorrow. Reply if the time or the details need to change, or call {{business.phone}}.\n\n— {{sender.name}}",
                },
                PackAutoStep {
                    anchor: "appointment",
                    offset_minutes: -120,
                    role: "reminder",
                    subject: "Your booking is in 2 hours",
                    body: "Hi {{contact.first_name}},\n\nA reminder that your booking with {{business.name}} is in 2 hours. Please have the details to hand.\n\n— {{sender.name}}",
                },
            ],
        },
        PackAutomation {
            key: "after-sale",
            name: "After-move check-in",
            description: "Ready-made and turned OFF: thank the customer the day after the move and check in a week later.",
            preset_key: "after-sale-follow-up",
            trigger_type: "PurchaseMade",
            group: "ongoing",
            counts_toward_cap: true,
            stop_rules: &["refund", "support_ticket_opened"],
            send_schedule_text: "1 day then 7 days after the move",
            steps: &[
                PackAutoStep {
                    anchor: "trigger",
                    offset_minutes: 1440,
                    role: "thank_you",
                    subject: "Thank you from {{business.name}}",
                    body: "Hi {{contact.first_name}},\n\nThank you for choosing {{business.name}}. If anything about the move was not as arranged, reply to this email and we will look into it.\n\n— {{sender.name}}",
                },
                PackAutoStep {
                    anchor: "trigger",
                    offset_minutes: 10080,
                    role: "check_in",
                    subject: "Checking in after your move",
                    body: "Hi {{contact.first_name}},\n\nOne week on — is there anything else you need from {{business.name}}? You can reach us at {{business.phone}} or reply to this email.\n\n— {{sender.name}}",
                },
            ],
        },
    ],
};

#[cfg(test)]
mod tests {
    use super::*;

    /// Copy that makes a legal, medical or results promise is refused here, before it can ship in an
    /// industry pack (David's rule for this card: "pack text makes no legal, medical or results
    /// promises").
    const BANNED: &[&str] = &[
        "guarantee",
        "guaranteed",
        "cure",
        "cures",
        "cured",
        "heal",
        "painless",
        "pain-free",
        "no pain",
        "no charge",
        "free of charge",
        "risk-free",
        "100%",
        "clinically",
        "fda approved",
        "legal advice",
        "we will win",
        "results are",
        "perfect teeth",
        "best in",
    ];

    fn all_text(p: &Pack) -> String {
        let mut s = String::new();
        s.push_str(p.description);
        s.push_str(p.pipeline.name);
        s.push_str(p.pipeline.description);
        for t in p.tags {
            s.push_str(t.name);
            s.push_str(t.description);
        }
        for sv in p.services {
            s.push_str(sv);
        }
        for e in p.emails {
            s.push_str(e.name);
            s.push_str(e.description);
            for st in e.steps {
                s.push_str(st.subject);
                s.push_str(st.body);
            }
        }
        for a in p.automations {
            s.push_str(a.name);
            s.push_str(a.description);
            for st in a.steps {
                s.push_str(st.subject);
                s.push_str(st.body);
            }
        }
        s.to_lowercase()
    }

    #[test]
    fn the_three_first_packs_exist_and_are_ordered_courier_dental_moving() {
        let codes: Vec<&str> = PACKS.iter().map(|p| p.code).collect();
        assert_eq!(codes, vec!["courier", "dental", "moving"]);
        assert_eq!(get(" Courier ").map(|p| p.code), Some("courier"));
        assert_eq!(get("dental").map(|p| p.name), Some("Dental"));
        assert_eq!(get("moving").map(|p| p.version), Some(1));
        assert!(get("unknown").is_none());
    }

    #[test]
    fn no_pack_text_makes_a_legal_medical_or_results_promise() {
        for p in PACKS {
            let text = all_text(p);
            for bad in BANNED {
                assert!(
                    !text.contains(bad),
                    "pack {} text contains the promise word {:?}",
                    p.code,
                    bad
                );
            }
        }
    }

    #[test]
    fn every_pack_marks_missing_facts_with_a_clear_placeholder() {
        for p in PACKS {
            let text = all_text(p);
            assert!(
                text.contains("[amber:"),
                "pack {} has no [AMBER: …] placeholder for facts the workspace must supply",
                p.code
            );
        }
    }

    #[test]
    fn every_pack_loads_a_full_kit() {
        for p in PACKS {
            assert!(!p.pipeline.name.is_empty());
            assert!(
                p.pipeline.stages.len() >= 5,
                "{} needs a real pipeline",
                p.code
            );
            assert!(p.pipeline.stages.iter().any(|s| s.is_won));
            assert!(p.pipeline.stages.iter().any(|s| s.is_lost));
            assert!(p.tags.len() >= 4, "{} needs tags", p.code);
            assert!(p.services.len() >= 4, "{} needs a service list", p.code);
            assert!(p.emails.len() >= 2, "{} needs emails", p.code);
            assert!(p.automations.len() >= 2, "{} needs automations", p.code);
            for e in p.emails {
                assert!(e.steps.len() >= 1);
                for st in e.steps {
                    assert!(!st.subject.trim().is_empty());
                    assert!(!st.body.trim().is_empty());
                }
            }
            for a in p.automations {
                assert!(!a.steps.is_empty());
                for st in a.steps {
                    assert!(["trigger", "appointment"].contains(&st.anchor));
                    assert!(!st.subject.trim().is_empty());
                    assert!(!st.body.trim().is_empty());
                }
            }
        }
    }

    #[test]
    fn every_pack_step_names_only_tokens_the_renderer_fills() {
        let filled = |token: &str| {
            let in_catalogue = crate::merge_tokens::CATALOG
                .iter()
                .any(|d| d.token == token);
            let bound = token.starts_with("contact.")
                || token.starts_with("business.")
                || token.starts_with("sender.")
                || token.starts_with("app.");
            in_catalogue && bound
        };
        for p in PACKS {
            let mut texts: Vec<&str> = Vec::new();
            for e in p.emails {
                for st in e.steps {
                    texts.push(st.subject);
                    texts.push(st.body);
                }
            }
            for a in p.automations {
                for st in a.steps {
                    texts.push(st.subject);
                    texts.push(st.body);
                }
            }
            for text in texts {
                for tok in crate::merge_tokens::tokens_in(text) {
                    assert!(
                        filled(&tok),
                        "pack {} names {{{{{}}}}} which the renderer does not fill",
                        p.code,
                        tok
                    );
                }
            }
        }
    }

    #[test]
    fn every_pack_automation_uses_a_real_preset_and_trigger() {
        let presets = [
            "new-lead-follow-up",
            "appointment-reminder",
            "after-sale-follow-up",
        ];
        let triggers = ["contact.created", "AppointmentBooked", "PurchaseMade"];
        for p in PACKS {
            for a in p.automations {
                assert!(
                    presets.contains(&a.preset_key),
                    "{} uses {:?}",
                    p.code,
                    a.preset_key
                );
                assert!(
                    triggers.contains(&a.trigger_type),
                    "{} uses {:?}",
                    p.code,
                    a.trigger_type
                );
            }
        }
    }
}
