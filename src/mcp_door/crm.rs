//! The objects a customer actually manages, as named tools on CoreSwift's MCP door
//! (kanban t_4c2c59c7).
//!
//! Why this module exists: the door could already reach every `/api/**` path through the generic
//! [`crate::mcp_door::API_TOOL_NAME`] tool, and it had twelve *reads*. But an agent that has to
//! discover the shape of `POST /api/lists` from the source is not the same product as one that is
//! offered `coreswift_create_list` with a schema. A capability the console has and the door does not
//! name is the defect this module closes: lists, tags, campaigns, portal files and portal clients now
//! have their own tools, and the objects a customer verifies first — contacts, deals, lists, tags,
//! campaigns — have writers.
//!
//! Two rules, identical to [`super::reads`]:
//!
//! 1. **The token is the tenancy boundary.** No read takes a workspace argument; the filter is inside
//!    the statement (`tenant_id::text = any($1::text[])`) and an empty scope matches nothing.
//! 2. **A writer runs the console's own handler.** Every write below goes through
//!    [`super::forward`], which re-issues the call against `/api/<path>` as a real user of the
//!    account — so tenancy, validation, audit and the app's own refusals are the ones the console
//!    has, never a second implementation that can drift.
//!
//! Nothing here deletes: the key that may not delete is capped before any handler runs
//! (`api_proxy::delete_refused`), and no tool in this module names a delete at all. Nothing here
//! sends either: the four irreversible arms (`campaigns/:id/activate`, `.../enroll`,
//! `.../triggers`, `comms/messages`) are refused at the one place both doors pass through.

use mcp_door::{Ctx, Registry, Role, ToolError, ToolSpec};
use serde_json::{json, Map, Value};
use sqlx::Row;

use super::forward;
use super::reads::{count, db, like, limit, page, s, scope, ts};
use super::{forward_destructive, forward_get};
use crate::AppState;

/// Every read name this module adds. The door's startup validation refuses a duplicate, and the
/// directory tool (`tools/list`) is what a client discovers, so the names are pinned here for the
/// census and for the proof script.
pub const OBJECT_READ_NAMES: [&str; 63] = [
    "coreswift_list_lists",
    "coreswift_list_list_members",
    "coreswift_list_tags",
    "coreswift_list_campaigns",
    "coreswift_list_files",
    "coreswift_list_portal_clients",
    // The two views a CEO reads after building the vocabulary (kanban t_21b29b36): what each tag
    // is used for, and what the automations it wired up actually did.
    "coreswift_tag_usage",
    "coreswift_automation_performance",
    // Sale tracking (kanban t_5595cd40): what each campaign / tracked link / automation sold, and
    // one sale's credit ("Credited to" + the earlier touches that helped).
    "coreswift_sales_attribution",
    "coreswift_sale_credit",
    // The daily call list (kanban t_60fb3c21): today's up-to-25 people, ranked by reason.
    "coreswift_call_list",
    // Referrals (kanban t_7b2f3629): who referred whom, the one reward, the settings.
    "coreswift_list_referrals",
    // Industry packs (kanban t_57952d51): the catalogue + loaded state, and a preview of a pack.
    "coreswift_list_industry_packs",
    "coreswift_preview_industry_pack",
    // AI next step (kanban t_b1f2de71): the ONE suggestion this contact's records support.
    "coreswift_contact_next_step",
    // Money left on the table (kanban t_8b1f5c98): the four groups — unpaid invoices, open quotes,
    // stalled deals, quiet leads.
    "coreswift_money_left_report",
    // Message cap (kanban t_3381e438): the account's four cap numbers and the waiting list.
    "coreswift_message_cap_settings",
    "coreswift_message_cap_held",
    // Quotes (kanban t_6adfc57b, Card 4): the quote book and the products/services list.
    "coreswift_list_quotes",
    "coreswift_get_quote",
    "coreswift_list_products",
    // E-signatures (kanban t_f606caf8, Card 5): the signature requests and one request's
    // fingerprint check.
    "coreswift_list_esign_documents",
    "coreswift_get_esign_document",
    "coreswift_verify_esign_document",
    // Invoices and payment links (kanban t_b921e0e6, Card 6).
    "coreswift_list_invoices",
    "coreswift_get_invoice",
    "coreswift_list_payment_links",
    "coreswift_get_payment_link",
    // Discount codes (kanban t_c90937c7, Card 6B): the code book.
    "coreswift_list_coupons",
    "coreswift_get_coupon",
    // Order bumps and one-click upsells (kanban t_2cfbb71f, Card 6C): the offer book.
    "coreswift_list_checkout_offers",
    "coreswift_get_checkout_offer",
    // The affiliate program (kanban t_7ed58583, Card 6E): the affiliate book and the payout view.
    "coreswift_list_affiliates",
    "coreswift_get_affiliate",
    "coreswift_list_affiliate_payouts",
    // Digital delivery (kanban t_134285b1, Card 6F): the product deliverables and the
    // per-purchase download access.
    "coreswift_list_deliverables",
    "coreswift_list_deliveries",
    "coreswift_get_delivery",
    // Win-back builder and report (kanban t_8b82d1c2, Card 9).
    "coreswift_win_back_options",
    "coreswift_win_back_preview",
    "coreswift_win_back_list",
    "coreswift_win_back_report",
    // Product catalogue (kanban t_f7f2e9da, Card 13): one item with its prices/variants/images/
    // deliverables/offers/coupons/links, the account's groups, one item's report and the money
    // ledger grouped by group.
    "coreswift_get_product",
    "coreswift_list_product_groups",
    "coreswift_product_report",
    "coreswift_product_revenue",
    // Subscriptions and renewal reminders (kanban t_80381fca, Card 15): the book, one
    // subscription in full (with its notices and charges) and the report.
    "coreswift_list_subscriptions",
    "coreswift_get_subscription",
    "coreswift_subscription_report",
    // Sponsorship records and rebooking (kanban t_a3ccbad0, Card 16): the sponsorship book, one
    // record in full (its ending reminders and events) and the report.
    "coreswift_list_sponsorships",
    "coreswift_get_sponsorship",
    "coreswift_sponsorship_report",
    // Government bid tracker (kanban t_60eb93ed, Card 17): the bid book sorted by the next
    // deadline and one bid in full (its reminder tasks and what was cleared).
    "coreswift_list_bids",
    "coreswift_get_bid",
    // Lead scoring (kanban t_30a87823): the rule book and one contact's score.
    "coreswift_list_scoring_rules",
    "coreswift_contact_score",
    // The playbook library v5 (kanban t_0a9c4d69, Card 18): the catalogue, one playbook, one pack,
    // this account's answers, the pending updates, the results report and the admin account list.
    "coreswift_library_catalog",
    "coreswift_library_playbook",
    "coreswift_library_pack",
    "coreswift_library_answers",
    "coreswift_library_updates",
    "coreswift_library_report",
    "coreswift_library_accounts",
];

/// Every writer name this module adds. Each needs a key that may write (`Role::Workspace`).
pub const OBJECT_WRITE_NAMES: [&str; 82] = [
    "coreswift_create_contact",
    "coreswift_update_contact",
    "coreswift_create_deal",
    "coreswift_update_deal",
    "coreswift_create_list",
    "coreswift_add_list_members",
    "coreswift_create_tag",
    "coreswift_assign_tag",
    "coreswift_create_campaign",
    // The rest of the tag vocabulary (kanban t_21b29b36): rename, delete, and the removal arm.
    // `delete_tag` and `remove_tag` are DESTRUCTIVE and are not offered at all to a key that may not
    // delete — the registry leaves them out, and `api_proxy::call` re-checks at the door.
    "coreswift_rename_tag",
    "coreswift_delete_tag",
    "coreswift_remove_tag",
    // Editing a campaign and its steps after creation (Giraudy CEO report, 2026-12-27).
    "coreswift_update_campaign",
    "coreswift_update_campaign_step",
    // Sale tracking (kanban t_5595cd40): the editable credit window (default 90 days).
    "coreswift_set_sales_credit_window",
    // The daily call list (kanban t_60fb3c21): save the result the person picked after a call.
    "coreswift_record_call_result",
    // "Mark job done" and the referral settings (kanban t_7b2f3629).
    "coreswift_mark_job_done",
    "coreswift_set_referral_settings",
    // Industry packs (kanban t_57952d51): load one pack once (nothing is sent).
    "coreswift_load_industry_pack",
    // AI next step (kanban t_b1f2de71): generate the suggestion, edit its draft, approve and send
    // (the one send door), dismiss until new activity.
    "coreswift_generate_contact_next_step",
    "coreswift_edit_contact_next_step",
    "coreswift_approve_contact_next_step",
    "coreswift_dismiss_contact_next_step",
    // Money left on the table (kanban t_8b1f5c98): ONE follow-up draft per person per group, into
    // the Approvals queue — nothing is sent.
    "coreswift_money_left_follow_up",
    // Message cap (kanban t_3381e438): save the four cap numbers; report a marketing text another
    // fleet app sent so it counts here.
    "coreswift_update_message_cap_settings",
    "coreswift_report_marketing_text",
    // Quotes (kanban t_6adfc57b, Card 4): create, edit (a sent quote becomes a new version), send
    // (locks it and returns the customer link) and start a new version.
    "coreswift_create_quote",
    "coreswift_update_quote",
    "coreswift_send_quote",
    "coreswift_revise_quote",
    // E-signatures (kanban t_f606caf8, Card 5): request a signature on an uploaded PDF or a sent
    // quote, send it (locks the document), and withdraw it. Nothing signs on the account's behalf.
    "coreswift_create_esign_request",
    "coreswift_create_quote_signature_request",
    "coreswift_send_esign_request",
    "coreswift_void_esign_request",
    // Invoices and payment links (kanban t_b921e0e6, Card 6): create an invoice (or from an
    // accepted quote), send it, void it, record a cash/cheque payment, refund a payment, and the
    // shareable checkout links. Nothing charges a card: a card payment is the customer's own press
    // on the hosted page.
    "coreswift_create_invoice",
    "coreswift_create_invoice_from_quote",
    "coreswift_send_invoice",
    "coreswift_void_invoice",
    "coreswift_record_invoice_payment",
    "coreswift_refund_invoice_payment",
    "coreswift_create_payment_link",
    "coreswift_update_payment_link",
    // Discount codes (kanban t_c90937c7, Card 6B): create a code and edit it (switch it off
    // instead of deleting a used one). A code is applied by putting its CODE on an invoice
    // (coreswift_create_invoice's coupon_code) or by the buyer typing it on the checkout.
    "coreswift_create_coupon",
    "coreswift_update_coupon",
    // Order bumps and one-click upsells (kanban t_2cfbb71f, Card 6C): create an offer and edit it
    // (switch it off instead of deleting one a buyer already saw).
    "coreswift_create_checkout_offer",
    "coreswift_update_checkout_offer",
    // The affiliate program (kanban t_7ed58583, Card 6E): partners, approving a commission, and
    // marking approved commissions paid with a reference.
    "coreswift_create_affiliate",
    "coreswift_update_affiliate",
    "coreswift_approve_affiliate_commission",
    "coreswift_mark_affiliate_payout_paid",
    // Digital delivery (kanban t_134285b1, Card 6F): the product's delivery settings, a link
    // deliverable, revoke/restore the download access, and resend the receipt.
    "coreswift_save_product_delivery",
    "coreswift_add_product_deliverable_link",
    "coreswift_revoke_delivery",
    "coreswift_restore_delivery",
    "coreswift_resend_delivery_receipt",
    // Win-back builder and report (kanban t_8b82d1c2, Card 9): create a win-back as a NORMAL
    // automation in draft, and run one win-back's scan now. Nothing sends until it is turned on.
    "coreswift_win_back_create",
    "coreswift_win_back_run",
    // Product catalogue (kanban t_f7f2e9da, Card 13): build the gallery a CEO bot sells from —
    // create/update an item (incl. archive and group), add a price, an option, an image, a group,
    // and mint a payment link for a chosen price.
    "coreswift_create_product",
    "coreswift_update_product",
    "coreswift_add_product_price",
    "coreswift_add_product_variant",
    "coreswift_add_product_image",
    "coreswift_create_product_group",
    "coreswift_create_product_payment_link",
    // Subscriptions and renewal reminders (kanban t_80381fca, Card 15).
    "coreswift_approve_subscription_reminders",
    "coreswift_set_subscription_retention",
    // Sponsorship records and rebooking (kanban t_a3ccbad0, Card 16).
    "coreswift_create_sponsorship",
    "coreswift_set_sponsorship_end_date",
    // Government bid tracker (kanban t_60eb93ed, Card 17): record a bid, move a deadline or a
    // status (Submitted / Lost / No bid clears the open tasks) and change the reminder days.
    "coreswift_create_bid",
    "coreswift_update_bid",
    "coreswift_set_bid_reminder_days",
    // Lead scoring (kanban t_30a87823).
    "coreswift_create_scoring_rule",
    "coreswift_update_scoring_rule",
    // The playbook library v5 (kanban t_0a9c4d69, Card 18).
    "coreswift_library_save_answers",
    "coreswift_library_install_playbook",
    "coreswift_library_install_pack",
    "coreswift_library_turn_on_playbook",
    "coreswift_library_turn_off_playbook",
    "coreswift_library_confirm_check",
    "coreswift_library_accept_update",
    "coreswift_library_confirm_gate",
    "coreswift_library_set_tier",
];

macro_rules! add_tool {
    ($reg:expr, $state:expr, $spec:expr, $handler:path) => {{
        let st = $state.clone();
        $reg.with_fn($spec, move |ctx: Ctx, args: Value| {
            let st = st.clone();
            Box::pin(async move { $handler(&st, &ctx, &args).await })
        })
    }};
}

pub fn register(reg: Registry, state: &AppState, allow_delete: bool) -> Registry {
    let reg = add_tool!(reg, state, list_lists_spec(), list_lists);
    let reg = add_tool!(reg, state, list_members_spec(), list_members);
    let reg = add_tool!(reg, state, list_tags_spec(), list_tags);
    let reg = add_tool!(reg, state, tag_usage_spec(), tag_usage);
    let reg = add_tool!(
        reg,
        state,
        automation_performance_spec(),
        automation_performance
    );
    let reg = add_tool!(reg, state, sales_attribution_spec(), sales_attribution);
    let reg = add_tool!(reg, state, sale_credit_spec(), sale_credit);
    let reg = add_tool!(reg, state, set_credit_window_spec(), set_credit_window);
    let reg = add_tool!(reg, state, call_list_spec(), call_list);
    let reg = add_tool!(reg, state, record_call_result_spec(), record_call_result);
    // "Mark job done" and referrals (kanban t_7b2f3629).
    let reg = add_tool!(reg, state, list_referrals_spec(), list_referrals);
    let reg = add_tool!(reg, state, mark_job_done_spec(), mark_job_done);
    let reg = add_tool!(
        reg,
        state,
        set_referral_settings_spec(),
        set_referral_settings
    );
    // Industry packs (kanban t_57952d51).
    let reg = add_tool!(reg, state, list_industry_packs_spec(), list_industry_packs);
    let reg = add_tool!(
        reg,
        state,
        preview_industry_pack_spec(),
        preview_industry_pack
    );
    let reg = add_tool!(reg, state, load_industry_pack_spec(), load_industry_pack);
    // AI next step (kanban t_b1f2de71).
    let reg = add_tool!(reg, state, contact_next_step_spec(), contact_next_step);
    let reg = add_tool!(
        reg,
        state,
        generate_contact_next_step_spec(),
        generate_contact_next_step
    );
    let reg = add_tool!(
        reg,
        state,
        edit_contact_next_step_spec(),
        edit_contact_next_step
    );
    let reg = add_tool!(
        reg,
        state,
        approve_contact_next_step_spec(),
        approve_contact_next_step
    );
    let reg = add_tool!(
        reg,
        state,
        dismiss_contact_next_step_spec(),
        dismiss_contact_next_step
    );
    // Money left on the table (kanban t_8b1f5c98).
    let reg = add_tool!(reg, state, money_left_report_spec(), money_left_report);
    let reg = add_tool!(
        reg,
        state,
        money_left_follow_up_spec(),
        money_left_follow_up
    );
    // Win-back builder and report (kanban t_8b82d1c2, Card 9).
    let reg = add_tool!(reg, state, win_back_options_spec(), win_back_options);
    let reg = add_tool!(reg, state, win_back_preview_spec(), win_back_preview);
    let reg = add_tool!(reg, state, win_back_list_spec(), win_back_list);
    let reg = add_tool!(reg, state, win_back_report_spec(), win_back_report);
    let reg = add_tool!(reg, state, win_back_create_spec(), win_back_create);
    let reg = add_tool!(reg, state, win_back_run_spec(), win_back_run);
    // Message cap (kanban t_3381e438).
    let reg = add_tool!(
        reg,
        state,
        message_cap_settings_spec(),
        message_cap_settings
    );
    let reg = add_tool!(
        reg,
        state,
        update_message_cap_settings_spec(),
        update_message_cap_settings
    );
    let reg = add_tool!(reg, state, message_cap_held_spec(), message_cap_held);
    // Quotes (kanban t_6adfc57b, Card 4).
    let reg = add_tool!(reg, state, list_quotes_spec(), list_quotes);
    let reg = add_tool!(reg, state, get_quote_spec(), get_quote);
    let reg = add_tool!(reg, state, list_products_spec(), list_products);
    let reg = add_tool!(reg, state, create_quote_spec(), create_quote);
    let reg = add_tool!(reg, state, update_quote_spec(), update_quote);
    let reg = add_tool!(reg, state, send_quote_spec(), send_quote);
    let reg = add_tool!(reg, state, revise_quote_spec(), revise_quote);
    // E-signatures (kanban t_f606caf8, Card 5).
    let reg = add_tool!(reg, state, list_esign_spec(), list_esign);
    let reg = add_tool!(reg, state, get_esign_spec(), get_esign);
    let reg = add_tool!(reg, state, verify_esign_spec(), verify_esign);
    let reg = add_tool!(reg, state, create_esign_spec(), create_esign);
    let reg = add_tool!(reg, state, create_esign_quote_spec(), create_esign_quote);
    let reg = add_tool!(reg, state, send_esign_spec(), send_esign);
    let reg = add_tool!(reg, state, void_esign_spec(), void_esign);
    // Invoices and payment links (kanban t_b921e0e6, Card 6).
    let reg = add_tool!(reg, state, list_invoices_spec(), list_invoices);
    let reg = add_tool!(reg, state, get_invoice_spec(), get_invoice);
    let reg = add_tool!(reg, state, list_payment_links_spec(), list_payment_links);
    let reg = add_tool!(reg, state, get_payment_link_spec(), get_payment_link);
    let reg = add_tool!(reg, state, create_invoice_spec(), create_invoice);
    let reg = add_tool!(
        reg,
        state,
        create_invoice_from_quote_spec(),
        create_invoice_from_quote
    );
    let reg = add_tool!(reg, state, send_invoice_spec(), send_invoice);
    let reg = add_tool!(reg, state, void_invoice_spec(), void_invoice);
    let reg = add_tool!(
        reg,
        state,
        record_invoice_payment_spec(),
        record_invoice_payment
    );
    let reg = add_tool!(
        reg,
        state,
        refund_invoice_payment_spec(),
        refund_invoice_payment
    );
    let reg = add_tool!(reg, state, create_payment_link_spec(), create_payment_link);
    let reg = add_tool!(reg, state, update_payment_link_spec(), update_payment_link);
    // Discount codes (kanban t_c90937c7, Card 6B).
    let reg = add_tool!(reg, state, list_coupons_spec(), list_coupons);
    let reg = add_tool!(reg, state, get_coupon_spec(), get_coupon);
    let reg = add_tool!(reg, state, create_coupon_spec(), create_coupon);
    let reg = add_tool!(reg, state, update_coupon_spec(), update_coupon);
    // Order bumps and one-click upsells (kanban t_2cfbb71f, Card 6C).
    let reg = add_tool!(reg, state, list_offers_spec(), list_offers);
    let reg = add_tool!(reg, state, get_offer_spec(), get_offer);
    let reg = add_tool!(reg, state, create_offer_spec(), create_offer);
    let reg = add_tool!(reg, state, update_offer_spec(), update_offer);
    // The affiliate program (kanban t_7ed58583, Card 6E).
    let reg = add_tool!(reg, state, list_affiliates_spec(), list_affiliates);
    let reg = add_tool!(reg, state, get_affiliate_spec(), get_affiliate);
    let reg = add_tool!(reg, state, create_affiliate_spec(), create_affiliate);
    let reg = add_tool!(reg, state, update_affiliate_spec(), update_affiliate);
    let reg = add_tool!(
        reg,
        state,
        list_affiliate_payouts_spec(),
        list_affiliate_payouts
    );
    let reg = add_tool!(
        reg,
        state,
        approve_affiliate_commission_spec(),
        approve_affiliate_commission
    );
    let reg = add_tool!(
        reg,
        state,
        mark_affiliate_payout_paid_spec(),
        mark_affiliate_payout_paid
    );
    // Digital delivery (kanban t_134285b1, Card 6F).
    let reg = add_tool!(reg, state, list_deliverables_spec(), list_deliverables);
    let reg = add_tool!(reg, state, list_deliveries_spec(), list_deliveries);
    let reg = add_tool!(reg, state, get_delivery_spec(), get_delivery);
    let reg = add_tool!(
        reg,
        state,
        save_product_delivery_spec(),
        save_product_delivery
    );
    let reg = add_tool!(
        reg,
        state,
        add_product_deliverable_link_spec(),
        add_product_deliverable_link
    );
    let reg = add_tool!(reg, state, revoke_delivery_spec(), revoke_delivery);
    let reg = add_tool!(reg, state, restore_delivery_spec(), restore_delivery);
    let reg = add_tool!(
        reg,
        state,
        resend_delivery_receipt_spec(),
        resend_delivery_receipt
    );
    // Product catalogue (kanban t_f7f2e9da, Card 13).
    let reg = add_tool!(reg, state, get_product_spec(), get_product);
    let reg = add_tool!(reg, state, list_product_groups_spec(), list_product_groups);
    let reg = add_tool!(reg, state, product_report_spec(), product_report);
    let reg = add_tool!(reg, state, product_revenue_spec(), product_revenue);
    let reg = add_tool!(reg, state, create_product_spec(), create_product);
    let reg = add_tool!(reg, state, update_product_spec(), update_product);
    let reg = add_tool!(reg, state, add_product_price_spec(), add_product_price);
    let reg = add_tool!(reg, state, add_product_variant_spec(), add_product_variant);
    let reg = add_tool!(reg, state, add_product_image_spec(), add_product_image);
    let reg = add_tool!(
        reg,
        state,
        create_product_group_spec(),
        create_product_group
    );
    let reg = add_tool!(
        reg,
        state,
        create_product_payment_link_spec(),
        create_product_payment_link
    );
    // Subscriptions and renewal reminders (kanban t_80381fca, Card 15).
    let reg = add_tool!(reg, state, list_subscriptions_spec(), list_subscriptions);
    let reg = add_tool!(reg, state, get_subscription_spec(), get_subscription);
    let reg = add_tool!(reg, state, subscription_report_spec(), subscription_report);
    let reg = add_tool!(
        reg,
        state,
        set_subscription_retention_spec(),
        set_subscription_retention
    );
    let reg = add_tool!(
        reg,
        state,
        approve_subscription_reminders_spec(),
        approve_subscription_reminders
    );
    // Sponsorship records and rebooking (kanban t_a3ccbad0, Card 16).
    let reg = add_tool!(reg, state, list_sponsorships_spec(), list_sponsorships);
    let reg = add_tool!(reg, state, get_sponsorship_spec(), get_sponsorship);
    let reg = add_tool!(reg, state, sponsorship_report_spec(), sponsorship_report);
    let reg = add_tool!(reg, state, create_sponsorship_spec(), create_sponsorship);
    let reg = add_tool!(
        reg,
        state,
        set_sponsorship_end_date_spec(),
        set_sponsorship_end_date
    );
    // Government bid tracker (kanban t_60eb93ed, Card 17).
    let reg = add_tool!(reg, state, list_bids_spec(), list_bids);
    let reg = add_tool!(reg, state, get_bid_spec(), get_bid);
    let reg = add_tool!(reg, state, create_bid_spec(), create_bid);
    let reg = add_tool!(reg, state, update_bid_spec(), update_bid);
    let reg = add_tool!(
        reg,
        state,
        set_bid_reminder_days_spec(),
        set_bid_reminder_days
    );
    let reg = add_tool!(
        reg,
        state,
        report_marketing_text_spec(),
        report_marketing_text
    );
    // The playbook library v5 (kanban t_0a9c4d69, Card 18).
    let reg = add_tool!(reg, state, library_catalog_spec(), library_catalog);
    let reg = add_tool!(reg, state, library_playbook_spec(), library_playbook);
    let reg = add_tool!(reg, state, library_pack_spec(), library_pack);
    let reg = add_tool!(reg, state, library_answers_spec(), library_answers);
    let reg = add_tool!(reg, state, library_updates_spec(), library_updates);
    let reg = add_tool!(reg, state, library_report_spec(), library_report);
    let reg = add_tool!(reg, state, library_accounts_spec(), library_accounts);
    let reg = add_tool!(
        reg,
        state,
        library_save_answers_spec(),
        library_save_answers
    );
    let reg = add_tool!(
        reg,
        state,
        library_install_playbook_spec(),
        library_install_playbook
    );
    let reg = add_tool!(
        reg,
        state,
        library_install_pack_spec(),
        library_install_pack
    );
    let reg = add_tool!(
        reg,
        state,
        library_turn_on_playbook_spec(),
        library_turn_on_playbook
    );
    let reg = add_tool!(
        reg,
        state,
        library_turn_off_playbook_spec(),
        library_turn_off_playbook
    );
    let reg = add_tool!(
        reg,
        state,
        library_confirm_check_spec(),
        library_confirm_check
    );
    let reg = add_tool!(
        reg,
        state,
        library_accept_update_spec(),
        library_accept_update
    );
    let reg = add_tool!(
        reg,
        state,
        library_confirm_gate_spec(),
        library_confirm_gate
    );
    let reg = add_tool!(reg, state, library_set_tier_spec(), library_set_tier);
    let reg = add_tool!(reg, state, list_campaigns_spec(), list_campaigns);
    let reg = add_tool!(reg, state, list_files_spec(), list_files);
    let reg = add_tool!(reg, state, portal_clients_spec(), portal_clients);
    let reg = add_tool!(reg, state, create_contact_spec(), create_contact);
    let reg = add_tool!(reg, state, update_contact_spec(), update_contact);
    let reg = add_tool!(reg, state, create_deal_spec(), create_deal);
    let reg = add_tool!(reg, state, update_deal_spec(), update_deal);
    let reg = add_tool!(reg, state, create_list_spec(), create_list);
    let reg = add_tool!(reg, state, add_list_members_spec(), add_list_members);
    let reg = add_tool!(reg, state, create_tag_spec(), create_tag);
    let reg = add_tool!(reg, state, assign_tag_spec(), assign_tag);
    let reg = add_tool!(reg, state, rename_tag_spec(), rename_tag);
    // A credential that may not delete is never OFFERED a destructive tool (the same rule the custom
    // object registry applies): the two removers are simply absent from its tool list.
    let reg = if allow_delete {
        let reg = add_tool!(reg, state, delete_tag_spec(), delete_tag);
        add_tool!(reg, state, remove_tag_spec(), remove_tag)
    } else {
        reg
    };
    let reg = add_tool!(reg, state, create_campaign_spec(), create_campaign);
    let reg = add_tool!(reg, state, update_campaign_spec(), update_campaign);
    let reg = add_tool!(
        reg,
        state,
        update_campaign_step_spec(),
        update_campaign_step
    );
    // Lead scoring (kanban t_30a87823): the four tools the Lead Scoring screen needs on the door.
    let reg = add_tool!(reg, state, list_scoring_rules_spec(), list_scoring_rules);
    let reg = add_tool!(reg, state, contact_score_spec(), contact_score);
    let reg = add_tool!(reg, state, create_scoring_rule_spec(), create_scoring_rule);
    add_tool!(reg, state, update_scoring_rule_spec(), update_scoring_rule)
}

// ── writes: one body builder, one forwarder ──────────────────────────────────────────────────

/// Copy the caller's arguments that the API actually accepts, dropping the absent ones so the
/// handler keeps what it already has instead of receiving a field of `null`.
fn body(args: &Value, keys: &[&str]) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(obj) = args.as_object() {
        for key in keys {
            if let Some(v) = obj.get(*key) {
                out.insert((*key).to_string(), v.clone());
            }
        }
    }
    out
}

fn required(args: &Value, key: &str) -> Result<String, ToolError> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .ok_or_else(|| ToolError::Invalid(format!("{key} is required")))
}

fn id_arg(args: &Value, key: &str) -> Result<String, ToolError> {
    let raw = required(args, key)?;
    uuid::Uuid::parse_str(&raw).map_err(|_| {
        ToolError::Invalid(format!("{key} must be the id the API returns, not a name"))
    })?;
    Ok(raw)
}

/// The contact fields the console's create form sends. `first_name` and `last_name` are required by
/// the handler itself, so requiring them here answers in the tool's own words instead of a 400.
///
/// `source` is here because the MCP door is a CAPTURE door (kanban t_63ea8a37): an agent that pushes
/// a lead from a Facebook page must be able to say so, or the one capture vocabulary
/// (`contacts::source`) would be complete everywhere except the door agents actually use. The server
/// normalises any spelling, so a tool call can say "facebook", "FB page" or "Source: Facebook".
const CONTACT_FIELDS: [&str; 16] = [
    "first_name",
    "last_name",
    "email",
    "phone",
    "title",
    "company",
    "company_id",
    "address_line1",
    "address_line2",
    "city",
    "state",
    "postal_code",
    "country",
    "notes",
    "metadata",
    "source",
];

/// `source` is FIRST TOUCH (`contacts::source::record` keeps the first value), so the update tool
/// deliberately does not offer it: a later edit must not rewrite where a person came from.
const CONTACT_UPDATE_FIELDS: [&str; 15] = [
    "first_name",
    "last_name",
    "email",
    "phone",
    "title",
    "company",
    "company_id",
    "address_line1",
    "address_line2",
    "city",
    "state",
    "postal_code",
    "country",
    "notes",
    "metadata",
];

const DEAL_FIELDS: [&str; 18] = [
    "name",
    "pipeline_id",
    "pipeline",
    "stage_id",
    "stage",
    "contact_id",
    "contact_email",
    "contact_name",
    "company_id",
    "company_name",
    "value",
    "currency",
    "probability",
    "expected_close_date",
    "owner_email",
    "source",
    "notes",
    "status",
];

// ── reads ────────────────────────────────────────────────────────────────────────────────────

fn list_lists_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_lists",
        "The saved lists in this workspace: name, the kind (static, or dynamic with rules), how many \
         contacts are in it right now, and whether it is active. Pass `q` to search the name. A \
         dynamic list maintains its own membership; a static one only holds the people you added.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "limit": { "type": "integer", "minimum": 1, "maximum": 200 },
            "q": { "type": "string", "description": "Optional case-insensitive search on the list name." }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn list_lists(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let rows = sqlx::query(
        "SELECT l.id, l.name, l.description, l.list_type, l.member_count, l.is_active,
                l.created_at, l.updated_at,
                coalesce(jsonb_array_length(l.dynamic_rules), 0)::bigint AS rule_count
           FROM lists l
          WHERE l.tenant_id::text = any($1::text[])
            AND ($2::text IS NULL OR l.name ILIKE $2)
          ORDER BY l.created_at DESC
          LIMIT $3",
    )
    .bind(scope(ctx))
    .bind(like(args))
    .bind(limit(ctx, args))
    .fetch_all(&st.db)
    .await
    .map_err(db)?;

    let items = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<uuid::Uuid, _>("id"),
                "name": s(r, "name"),
                "description": s(r, "description"),
                "kind": s(r, "list_type"),
                "member_count": r.get::<Option<i32>, _>("member_count"),
                "rule_count": count(r, "rule_count"),
                "is_active": r.get::<Option<bool>, _>("is_active"),
                "created_at": ts(r, "created_at"),
                "updated_at": ts(r, "updated_at"),
            })
        })
        .collect();
    Ok(page(items))
}

fn list_members_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_list_members",
        "The contacts inside one list of this workspace, with the name, email and phone this account \
         holds for each. A list id from another workspace answers not_found. A dynamic list answers \
         the people its rules select right now.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "list_id": { "type": "string", "description": "The list id (a uuid) from coreswift_list_lists." },
            "limit": { "type": "integer", "minimum": 1, "maximum": 200 },
            "q": { "type": "string", "description": "Optional case-insensitive search on name or email." }
        },
        "required": ["list_id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn list_members(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let list_id = ctx.uuid_arg(args, "list_id")?;
    // The list must belong to this token, or its members are not this caller's business: asking for
    // a foreign list answers not_found rather than an empty page that implies the list exists.
    let owned: Option<uuid::Uuid> = sqlx::query_scalar(
        "SELECT id FROM lists WHERE id = $1 AND tenant_id::text = any($2::text[])",
    )
    .bind(list_id)
    .bind(scope(ctx))
    .fetch_optional(&st.db)
    .await
    .map_err(db)?;
    if owned.is_none() {
        return Err(ToolError::NotFound);
    }
    let rows = sqlx::query(
        "SELECT c.id, c.first_name, c.last_name, c.email, c.phone, m.added_at, m.added_manually
           FROM list_members m
           JOIN contacts c ON c.id = m.contact_id
          WHERE m.list_id = $2
            AND m.tenant_id::text = any($1::text[])
            AND c.tenant_id::text = any($1::text[])
            AND ($3::text IS NULL
                 OR c.first_name ILIKE $3 OR c.last_name ILIKE $3 OR c.email ILIKE $3)
          ORDER BY m.added_at DESC
          LIMIT $4",
    )
    .bind(scope(ctx))
    .bind(list_id)
    .bind(like(args))
    .bind(limit(ctx, args))
    .fetch_all(&st.db)
    .await
    .map_err(db)?;

    let items = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<uuid::Uuid, _>("id"),
                "first_name": s(r, "first_name"),
                "last_name": s(r, "last_name"),
                "email": s(r, "email"),
                "phone": s(r, "phone"),
                "added_at": ts(r, "added_at"),
                "added_by_hand": r.get::<Option<bool>, _>("added_manually"),
            })
        })
        .collect();
    Ok(page(items))
}

fn list_tags_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_tags",
        "The tags in this workspace, with the category each belongs to and how many contacts carry \
         it. Tags classify contacts and are also the vocabulary another app in the suite uses to hand \
         a lead over, so a tag the console calls agreed is the one that provisions.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "limit": { "type": "integer", "minimum": 1, "maximum": 200 },
            "q": { "type": "string", "description": "Optional case-insensitive search on the tag name." }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn list_tags(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let rows = sqlx::query(
        "SELECT t.id, t.name, t.color, t.is_dynamic, t.is_active, t.created_at,
                tc.name AS category,
                (SELECT count(*) FROM tag_assignments ta
                  WHERE ta.tag_id = t.id AND ta.tenant_id::text = any($1::text[])) AS contacts
           FROM tags t
           LEFT JOIN tag_categories tc ON tc.id = t.category_id AND tc.tenant_id = t.tenant_id
          WHERE t.tenant_id::text = any($1::text[])
            AND ($2::text IS NULL OR t.name ILIKE $2)
          ORDER BY t.name
          LIMIT $3",
    )
    .bind(scope(ctx))
    .bind(like(args))
    .bind(limit(ctx, args))
    .fetch_all(&st.db)
    .await
    .map_err(db)?;

    let items = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<uuid::Uuid, _>("id"),
                "name": s(r, "name"),
                "category": s(r, "category"),
                "color": s(r, "color"),
                "dynamic": r.get::<Option<bool>, _>("is_dynamic"),
                "is_active": r.get::<Option<bool>, _>("is_active"),
                "contacts": count(r, "contacts"),
                "created_at": ts(r, "created_at"),
            })
        })
        .collect();
    Ok(page(items))
}

fn list_campaigns_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_campaigns",
        "The email campaigns of this workspace: name, status (draft until a person activates it), how \
         many steps it holds and how many people are inside it. Creating and editing a campaign is \
         allowed on this door; ACTIVATING it is not, because that starts sending.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "limit": { "type": "integer", "minimum": 1, "maximum": 200 },
            "q": { "type": "string", "description": "Optional case-insensitive search on the campaign name." }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn list_campaigns(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let rows = sqlx::query(
        "SELECT c.id, c.name, c.description, c.status, c.created_at, c.updated_at,
                (SELECT count(*) FROM email_campaign_steps sp WHERE sp.campaign_id = c.id) AS steps,
                (SELECT count(*) FROM email_campaign_enrollments e
                  WHERE e.campaign_id = c.id) AS enrolled,
                (SELECT count(*) FROM email_campaign_enrollments e
                  WHERE e.campaign_id = c.id AND e.completed_at IS NULL) AS in_flight
           FROM email_campaigns c
          WHERE c.tenant_id::text = any($1::text[])
            AND ($2::text IS NULL OR c.name ILIKE $2)
          ORDER BY c.created_at DESC
          LIMIT $3",
    )
    .bind(scope(ctx))
    .bind(like(args))
    .bind(limit(ctx, args))
    .fetch_all(&st.db)
    .await
    .map_err(db)?;

    let items = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<uuid::Uuid, _>("id"),
                "name": s(r, "name"),
                "description": s(r, "description"),
                "status": s(r, "status"),
                "steps": count(r, "steps"),
                "enrolled": count(r, "enrolled"),
                "in_flight": count(r, "in_flight"),
                "created_at": ts(r, "created_at"),
                "updated_at": ts(r, "updated_at"),
            })
        })
        .collect();
    Ok(page(items))
}

fn list_files_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_files",
        "Files shared with clients through this workspace's portal: name, type, size, status and who \
         it belongs to. The stored object key and hash are NOT returned — the download is the only \
         way to the bytes, and it goes through the console.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "limit": { "type": "integer", "minimum": 1, "maximum": 200 },
            "q": { "type": "string", "description": "Optional case-insensitive search on the file name." }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn list_files(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let rows = sqlx::query(
        "SELECT f.id, f.filename, f.content_type, f.size_bytes, f.status, f.created_at,
                f.uploaded_by_kind, f.uploaded_by_email,
                c.first_name, c.last_name, c.email
           FROM portal_files f
           LEFT JOIN contacts c ON c.id = f.contact_id AND c.tenant_id = f.tenant_id
          WHERE f.tenant_id::text = any($1::text[])
            AND ($2::text IS NULL OR f.filename ILIKE $2)
          ORDER BY f.created_at DESC
          LIMIT $3",
    )
    .bind(scope(ctx))
    .bind(like(args))
    .bind(limit(ctx, args))
    .fetch_all(&st.db)
    .await
    .map_err(db)?;

    let items = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<uuid::Uuid, _>("id"),
                "filename": s(r, "filename"),
                "content_type": s(r, "content_type"),
                "size_bytes": r.get::<Option<i64>, _>("size_bytes"),
                "status": s(r, "status"),
                "contact": {
                    "first_name": s(r, "first_name"),
                    "last_name": s(r, "last_name"),
                    "email": s(r, "email"),
                },
                "uploaded_by": { "kind": s(r, "uploaded_by_kind"), "email": s(r, "uploaded_by_email") },
                "created_at": ts(r, "created_at"),
            })
        })
        .collect();
    Ok(page(items))
}

fn portal_clients_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_portal_clients",
        "Every client of this workspace and the state of their portal sign-in, exactly as the Clients \
         screen reads it: invited, active, expired, revoked, or never invited, with the last link \
         that was sent and the files that belong to them. Reading never sends anything — inviting a \
         client is a person's click in the console.",
    )
    .schema(json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn portal_clients(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    // Forwarded rather than re-stated: the console's handler derives each client's STATE from the
    // sign-in records themselves (`portal_state`), and a second derivation here would be free to
    // disagree with the screen the customer is looking at. `forward` answers `{status, body}` for a
    // writer that wants to see the code; a READ hands the caller the body, so the shape a model gets
    // here is the same shape the console reads.
    let answered = forward(st, ctx, "GET", "portal-admin/clients", json!({})).await?;
    Ok(answered.get("body").cloned().unwrap_or(answered))
}

// ── writes ───────────────────────────────────────────────────────────────────────────────────

fn create_contact_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_contact",
        "WRITE. Add one person to this workspace. First and last name are required; everything else \
         is optional, and an email that matches an existing contact is answered by the app's own \
         duplicate rules rather than silently creating a second one. `source` says WHERE the person \
         came from (Facebook, Instagram, Google, LinkedIn, TikTok, YouTube, QR, Web-to-Lead, Import, \
         Inbound Email, Booking, Purchase, Referral, Manual, API, Other; any other spelling becomes \
         Other and an omitted one is Manual) and is stored as the card's source plus its \
         `Source: <name>` tag, which is what puts a captured lead on the Prospect list. Scoped to \
         your account, audited.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "first_name": { "type": "string" },
            "last_name": { "type": "string" },
            "email": { "type": "string" },
            "phone": { "type": "string" },
            "title": { "type": "string", "description": "Job title." },
            "company": { "type": "string", "description": "Employer, free text." },
            "city": { "type": "string" },
            "state": { "type": "string" },
            "country": { "type": "string" },
            "notes": { "type": "string" },
            "source": {
                "type": "string",
                "description": "Where this person came from: Facebook, Instagram, Google, LinkedIn, \
                                TikTok, YouTube, QR, Web-to-Lead, Import, Inbound Email, Booking, \
                                Purchase, Referral, Manual, API or Other. Recorded once (first touch) \
                                and tagged `Source: <name>`."
            }
        },
        "required": ["first_name", "last_name"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_contact(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    required(args, "first_name")?;
    required(args, "last_name")?;
    let body = body(args, &CONTACT_FIELDS);
    forward(st, ctx, "POST", "contacts", Value::Object(body)).await
}

fn update_contact_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_contact",
        "WRITE. Change fields on one contact of this workspace. Only the fields you send change; a \
         field you omit keeps its stored value. A contact in another workspace answers not_found. \
         Where the person came from (`source`) is recorded once at capture and is not changed here.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "The contact id (a uuid) from coreswift_list_contacts." },
            "first_name": { "type": "string" },
            "last_name": { "type": "string" },
            "email": { "type": "string" },
            "phone": { "type": "string" },
            "title": { "type": "string" },
            "company": { "type": "string" },
            "city": { "type": "string" },
            "state": { "type": "string" },
            "country": { "type": "string" },
            "notes": { "type": "string" }
        },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn update_contact(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    let mut fields = CONTACT_UPDATE_FIELDS.to_vec();
    fields.push("id");
    let body = body(args, &fields);
    if body.len() < 2 {
        return Err(ToolError::Invalid(
            "name at least one field to change besides id".to_string(),
        ));
    }
    forward(
        st,
        ctx,
        "PATCH",
        &format!("contacts/{id}"),
        Value::Object(body),
    )
    .await
}

fn create_deal_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_deal",
        "WRITE. Add one deal to a pipeline of this workspace. Give it a name and either a pipeline id \
         or a pipeline name; a stage and the contact may name an id or a value, and the app links or \
         creates the contact the same way the console does. Scoped to your account, audited.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "name": { "type": "string", "description": "The deal name." },
            "pipeline_id": { "type": "string" },
            "pipeline": { "type": "string", "description": "The pipeline name, when no id is known." },
            "stage_id": { "type": "string" },
            "stage": { "type": "string", "description": "The stage name, when no id is known." },
            "contact_id": { "type": "string" },
            "contact_email": { "type": "string", "description": "An email the app matches to a contact." },
            "value": { "type": "number" },
            "currency": { "type": "string", "description": "ISO code; the account's own currency when omitted." },
            "probability": { "type": "integer", "minimum": 0, "maximum": 100 },
            "expected_close_date": { "type": "string", "description": "YYYY-MM-DD." },
            "notes": { "type": "string" }
        },
        "required": ["name"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_deal(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    required(args, "name")?;
    let body = body(args, &DEAL_FIELDS);
    forward(st, ctx, "POST", "deals", Value::Object(body)).await
}

fn update_deal_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_deal",
        "WRITE. Change one deal of this workspace: its value, stage, owner, close date or status. Only \
         the fields you send change. Moving a stage and marking the deal won or lost write the same \
         history the console writes, because it is the console's handler.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "The deal id (a uuid) from coreswift_list_deals." },
            "name": { "type": "string" },
            "stage_id": { "type": "string" },
            "stage": { "type": "string" },
            "value": { "type": "number" },
            "currency": { "type": "string" },
            "probability": { "type": "integer", "minimum": 0, "maximum": 100 },
            "expected_close_date": { "type": "string" },
            "status": { "type": "string", "enum": ["open", "won", "lost"] },
            "lost_reason": { "type": "string" },
            "notes": { "type": "string" }
        },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn update_deal(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    let mut fields = DEAL_FIELDS.to_vec();
    fields.push("id");
    let payload = body(args, &fields);
    if payload.len() < 2 {
        return Err(ToolError::Invalid(
            "name at least one field to change besides id".to_string(),
        ));
    }
    forward(
        st,
        ctx,
        "PATCH",
        &format!("deals/{id}"),
        Value::Object(payload),
    )
    .await
}

fn create_list_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_list",
        "WRITE. Create a list of contacts in this workspace. A static list starts empty and you add \
         people; a dynamic list carries rules and keeps its own membership. The list starts active.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "description": { "type": "string" },
            "list_type": { "type": "string", "enum": ["static", "dynamic"] }
        },
        "required": ["name"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_list(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    required(args, "name")?;
    let payload = body(args, &["name", "description", "list_type", "rules"]);
    forward(st, ctx, "POST", "lists", Value::Object(payload)).await
}

fn add_list_members_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_add_list_members",
        "WRITE. Put one contact into one list of this workspace, exactly as the console's Add member \
         does. Call it once per contact. A contact or list of another workspace answers not_found.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "list_id": { "type": "string" },
            "contact_id": { "type": "string" }
        },
        "required": ["list_id", "contact_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn add_list_members(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let list_id = id_arg(args, "list_id")?;
    let contact_id = id_arg(args, "contact_id")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("lists/{list_id}/members"),
        json!({ "contact_id": contact_id }),
    )
    .await
}

fn create_tag_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_tag",
        "WRITE. Create one tag in this workspace, optionally inside a tag category and with a colour. \
         IDEMPOTENT BY NAME: a second call with a name the workspace already has answers the SAME \
         tag (its id included) instead of duplicating or refusing, so a vocabulary script can be \
         re-run safely. A tag in a one-tag-at-a-time category replaces the others in that category \
         when applied.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "color": { "type": "string", "description": "A CSS colour, e.g. #4f46e5." },
            "category_id": { "type": "string" }
        },
        "required": ["name"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_tag(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    required(args, "name")?;
    let payload = body(args, &["name", "color", "category_id", "parent_id"]);
    forward(st, ctx, "POST", "tags", Value::Object(payload)).await
}

fn assign_tag_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_assign_tag",
        "WRITE. Apply one tag to one contact of this workspace, by `tag_id` OR by `name`. Applying a \
         tag is how a lead is marked for another app in the suite, so the app's category rules \
         apply: a tag in a one-tag-at-a-time category removes the others in that category from the \
         contact. IDEMPOTENT: applying the same tag twice is one assignment.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "tag_id": { "type": "string", "description": "The tag's id, when known." },
            "name": { "type": "string", "description": "The tag's name, e.g. \"Source: Google\"." },
            "contact_id": { "type": "string" }
        },
        "required": ["contact_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn assign_tag(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let contact_id = id_arg(args, "contact_id")?;
    // Either an id or the tag's NAME (kanban t_21b29b36). A CEO that has just created "Source:
    // Google" over the door knows its name; requiring it to re-read the list for an id is the kind
    // of friction that makes a vocabulary drift. The v1 arm resolves both and is idempotent, so the
    // second apply answers the same assignment.
    let reference = match args.get("tag_id") {
        Some(_) => {
            let tag_id = id_arg(args, "tag_id")?;
            json!({ "tag_id": tag_id })
        }
        None => json!({ "name": required(args, "name")? }),
    };
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/contacts/{contact_id}/tags"),
        reference,
    )
    .await
}

fn rename_tag_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_rename_tag",
        "WRITE. Rename one tag of this workspace. The rename keeps the tag's id, so every contact \
         already carrying it keeps it, and every automation that names it keeps firing. A name \
         another tag of this workspace already holds is refused — rename onto a duplicate would \
         merge two vocabularies by accident.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "tag_id": { "type": "string", "description": "The id the API returns." },
            "name": { "type": "string", "description": "The new name, e.g. \"Lifecycle: Customer\"." }
        },
        "required": ["tag_id", "name"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn rename_tag(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let tag_id = id_arg(args, "tag_id")?;
    let name = required(args, "name")?;
    forward(
        st,
        ctx,
        "PATCH",
        &format!("tags/{tag_id}"),
        json!({ "name": name }),
    )
    .await
}

fn delete_tag_spec() -> ToolSpec {
    ToolSpec::destructive(
        "coreswift_delete_tag",
        "DESTRUCTIVE. Delete one tag outright. REFUSED while an automation rule, an email \
         sequence, a deal-stage automation or an integration mapping still names it — the refusal \
         names the rule or sequence, because deleting through a live reference would silently \
         unhook it. Remove those references first.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "tag_id": { "type": "string" } },
        "required": ["tag_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn delete_tag(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let tag_id = id_arg(args, "tag_id")?;
    forward_destructive(st, ctx, "DELETE", &format!("tags/{tag_id}"), Value::Null).await
}

fn remove_tag_spec() -> ToolSpec {
    ToolSpec::destructive(
        "coreswift_remove_tag",
        "DESTRUCTIVE. Remove one tag from one contact, leaving the tag itself in the workspace. \
         Idempotent: removing a tag the contact does not carry answers removed=false, not an error.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "tag_id": { "type": "string" },
            "contact_id": { "type": "string" }
        },
        "required": ["tag_id", "contact_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn remove_tag(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let tag_id = id_arg(args, "tag_id")?;
    let contact_id = id_arg(args, "contact_id")?;
    // The assignment row, scoped to the caller's workspace. None = the contact does not carry it,
    // which is the idempotent success the tool promised.
    let assignment: Option<uuid::Uuid> = sqlx::query_scalar(
        "SELECT id FROM tag_assignments
          WHERE tag_id = $1 AND entity_type = 'contact' AND entity_id = $2
            AND tenant_id::text = any($3::text[])
          LIMIT 1",
    )
    .bind(uuid::Uuid::parse_str(&tag_id).map_err(|_| ToolError::Invalid("tag_id".into()))?)
    .bind(uuid::Uuid::parse_str(&contact_id).map_err(|_| ToolError::Invalid("contact_id".into()))?)
    .bind(scope(ctx))
    .fetch_optional(&st.db)
    .await
    .map_err(db)?;
    let Some(assignment) = assignment else {
        return Ok(json!({ "removed": false, "tag_id": tag_id, "contact_id": contact_id }));
    };
    forward_destructive(
        st,
        ctx,
        "DELETE",
        &format!("tags/assign/{assignment}"),
        Value::Null,
    )
    .await
}

fn tag_usage_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_tag_usage",
        "What each tag of this workspace is used for: how many contacts carry it (deleted contacts \
         are not counted) and the category it belongs to. Read this after building a vocabulary to \
         see which words the account actually applies.",
    )
    .schema(json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn tag_usage(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/analytics/tags").await
}

fn automation_performance_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_automation_performance",
        "What the automations did. `rules`: each automation rule with its execution count, the \
         delayed actions it scheduled and completed, and the channel it works in (email / sms / \
         internal). `sequences`: each email sequence with enrolled, active, completed, goal exits, \
         replies, unsubscribes, conversion %, opt-outs and opt-out rate, and the channel split of \
         the messages sent to the people inside it.",
    )
    .schema(json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn automation_performance(
    st: &AppState,
    ctx: &Ctx,
    _args: &Value,
) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/analytics/automations").await
}

fn sales_attribution_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_sales_attribution",
        "What each campaign, tracked link and automation SOLD, from won deals. Choose a view: \
         'campaign' (default), 'link' or 'automation'. Every group carries the number of sales, \
         the revenue and the list of sales behind the number; an 'Unknown' row and a 'UTM only' row \
         are always present. Revenue is per currency (currencies are never added together) and is \
         the money paid on a deal's own purchase records, or the deal's value when it has none; a \
         refund lowers the sale it belongs to.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "view": { "type": "string", "enum": ["campaign", "link", "automation"] }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn sales_attribution(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let view = args
        .get("view")
        .and_then(|v| v.as_str())
        .unwrap_or("campaign");
    if !matches!(view, "campaign" | "link" | "automation") {
        return Err(ToolError::Invalid(
            "view must be campaign, link or automation".into(),
        ));
    }
    forward_get(st, ctx, &format!("v1/analytics/sales?view={view}")).await
}

fn sale_credit_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_sale_credit",
        "One won deal's sale credit: who it was CREDITED TO (the last tracked-link click inside the \
         credit window, or 'UTM only' / 'Unknown' when there was none), the earlier touches that \
         helped, and the money behind it (the deal's own purchase records, refunds removed).",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "opportunity_id": { "type": "string", "description": "The won deal's id (a uuid)." }
        },
        "required": ["opportunity_id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn sale_credit(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "opportunity_id")?;
    forward_get(st, ctx, &format!("v1/analytics/sales/deal/{id}")).await
}

fn set_credit_window_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_set_sales_credit_window",
        "WRITE. Change how many days back a sale looks for the tracked-link click that gets credit \
         (default 90). A sale is credited to the LAST link click inside this window before the sale. \
         The change applies to sales credited from now on; sales already credited keep the window \
         they were credited with.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "days": { "type": "integer", "minimum": 1, "maximum": 3650 }
        },
        "required": ["days"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn set_credit_window(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let days = args
        .get("days")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| ToolError::Invalid("days".into()))?;
    forward(
        st,
        ctx,
        "PATCH",
        "v1/analytics/sales/window",
        json!({ "days": days }),
    )
    .await
}

// ── THE DAILY CALL LIST (kanban t_60fb3c21) ───────────────────────────────────────────────────

fn call_list_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_call_list",
        "Today's call list: up to 25 people, one row each, ranked by the FIRST reason that fits — \
         1 a callback due today or overdue, 2 a reply waiting for an answer, 3 ready now (booked, \
         asked for a quote or called in during the last 72 hours), 4 quote viewed not accepted, \
         5 invoice overdue, 6 hot score. Each row carries the phone, the reason, the last activity \
         and the Call link (the phone's dialer, or MissedCall Respondr when this account has it \
         connected). Opted-out people, contacts without a dialable phone, and anyone called in the \
         last 24 hours (unless a callback is due) are left out. Read-only: CoreSwift never places \
         a call.",
    )
    .schema(json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn call_list(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/call-list/today").await
}

fn record_call_result_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_record_call_result",
        "WRITE. Save the result after a call, on the contact's own timeline: 'reached', \
         'voicemail', 'no_answer', 'not_interested', or 'callback' (which needs callback_on, the \
         date to call back — they come back to the top of the list on that day). 'not_interested' \
         also stops the contact's Sales follow-up and keeps them off every future list; 'reached' \
         closes their waiting reply task. Send the same client_ref twice and it is ONE result.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "contact_id": { "type": "string", "description": "The contact the call was made to (the id the API returns)." },
            "outcome": { "type": "string", "enum": ["reached", "voicemail", "no_answer", "not_interested", "callback"] },
            "callback_on": { "type": "string", "description": "YYYY-MM-DD. Required when outcome is 'callback'." },
            "note": { "type": "string", "description": "Optional short note about the call." },
            "client_ref": { "type": "string", "description": "Optional idempotency key: the same value twice saves ONE result." }
        },
        "required": ["contact_id", "outcome"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn record_call_result(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let contact_id = id_arg(args, "contact_id")?;
    let outcome = required(args, "outcome")?;
    let payload = body(args, &["callback_on", "note", "client_ref"]);
    let mut obj = payload;
    obj.insert("contact_id".to_string(), json!(contact_id));
    obj.insert("outcome".to_string(), json!(outcome));
    forward(st, ctx, "POST", "v1/call-list/results", Value::Object(obj)).await
}

// ── "MARK JOB DONE" AND REFERRALS (kanban t_7b2f3629) ────────────────────────────────────────

fn list_referrals_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_referrals",
        "The referral programme of this workspace: who referred whom, whether the referred person \
         is still waiting, qualified (they booked or bought) or was a self-referral (earns \
         nothing), the ONE reward a referrer earned and the IncentiveSwift campaign it names, plus \
         the settings (what earns the reward: 'books' or 'buys') and whether the ready-made \
         'Job done' automation is on or still a draft.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "limit": { "type": "integer", "description": "How many referrals to return (1-200, default 100)." }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn list_referrals(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let limit = args
        .get("limit")
        .and_then(|v| v.as_i64())
        .unwrap_or(100)
        .clamp(1, 200);
    let path = format!("v1/referrals?limit={limit}");
    forward_get(st, ctx, &path).await
}

fn mark_job_done_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_mark_job_done",
        "WRITE. Mark a deal or a booking 'job done' — the same button the console has. This \
         starts the workspace's JobDone automation (the ready-made one asks for a review after 1 \
         day, reminds once after 4 days, then asks for a referral after 7 days). Pressing it a \
         second time changes nothing and starts nothing again: one job, one automation.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "kind": { "type": "string", "enum": ["deal", "booking"] },
            "id": { "type": "string", "description": "The deal id or the booking order id (the id the API returns)." }
        },
        "required": ["kind", "id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn mark_job_done(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let kind = required(args, "kind")?;
    if kind != "deal" && kind != "booking" {
        return Err(ToolError::Invalid(
            "kind must be 'deal' or 'booking'".to_string(),
        ));
    }
    let id = id_arg(args, "id")?;
    forward(
        st,
        ctx,
        "POST",
        "v1/job-done",
        json!({ "kind": kind, "id": id }),
    )
    .await
}

fn set_referral_settings_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_set_referral_settings",
        "WRITE. Choose what earns a referral reward — 'books' (the referred person books) or \
         'buys' (the referred person buys) — and which IncentiveSwift campaign is the reward \
         (the campaign's id from the workspace's own connected IncentiveSwift list). Clearing the \
         campaign leaves the referral request working with no reward.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "reward_trigger": { "type": "string", "enum": ["books", "buys"] },
            "incentiveswift_campaign_id": { "type": "string", "description": "The IncentiveSwift campaign id, or empty/'none' to clear it." }
        },
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn set_referral_settings(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let mut obj = body(args, &["reward_trigger", "incentiveswift_campaign_id"]);
    if obj.is_empty() {
        return Err(ToolError::Invalid(
            "send reward_trigger ('books' or 'buys') and/or incentiveswift_campaign_id".to_string(),
        ));
    }
    if let Some(v) = obj
        .get("incentiveswift_campaign_id")
        .and_then(|v| v.as_str())
    {
        if v.trim().is_empty() || v.trim().eq_ignore_ascii_case("none") {
            obj.insert("clear_campaign".to_string(), json!(true));
        }
    }
    forward(st, ctx, "PUT", "v1/referrals/settings", Value::Object(obj)).await
}

fn list_industry_packs_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_industry_packs",
        "The industry packs this app carries (Courier, Dental, Moving) — each adds ONE pipeline, \
         tags, a service list without prices, draft emails and DRAFT automations — plus which \
         packs THIS workspace already loaded and at what version.",
    )
    .schema(json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn list_industry_packs(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/industry-packs").await
}

fn preview_industry_pack_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_preview_industry_pack",
        "Preview exactly what loading an industry pack will add to this workspace (pipeline and \
         stages, tags, services with no price, draft emails, draft automations), or that it is \
         already loaded and will add nothing. Read-only — changes nothing.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "pack_code": { "type": "string", "enum": ["courier", "dental", "moving"] }
        },
        "required": ["pack_code"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

fn pack_code_arg(args: &Value) -> Result<String, ToolError> {
    let code = required(args, "pack_code")?;
    if !code
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(ToolError::Invalid(
            "pack_code must be a catalogue code such as 'courier', 'dental' or 'moving'"
                .to_string(),
        ));
    }
    Ok(code.to_ascii_lowercase())
}

async fn preview_industry_pack(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let code = pack_code_arg(args)?;
    forward_get(st, ctx, &format!("v1/industry-packs/{code}/preview")).await
}

fn load_industry_pack_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_load_industry_pack",
        "WRITE. Load an industry pack once into this workspace: ONE pipeline with its own stages, \
         tags, a service list WITHOUT prices, draft emails and DRAFT automations. Nothing is sent \
         and existing records are never overwritten (a taken name gets the pack name added). \
         Loading the same pack twice adds nothing the second time.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "pack_code": { "type": "string", "enum": ["courier", "dental", "moving"] }
        },
        "required": ["pack_code"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn load_industry_pack(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let code = pack_code_arg(args)?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/industry-packs/{code}/load"),
        json!({}),
    )
    .await
}

// ── AI NEXT STEP (kanban t_b1f2de71) — the contact record's "Next step" box on the MCP door ────
// The same handlers the console screen calls: the suggestion and its reason point at real records,
// the drafted message is an agent_drafts draft, and approving is the ONE send door. Nothing is sent
// by a read, and nothing is sent until an approve call.

fn contact_next_step_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_contact_next_step",
        "READ. The saved 'Next step' suggestion for ONE contact in this workspace: ONE suggestion, \
         the short reason (pointing at real records — an open quote/proposal, a reply nobody has \
         answered, a call back due), the facts it cites, and the drafted message with its approval \
         status. Sends nothing; generates nothing.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "contact_id": { "type": "string", "description": "The contact's id." } },
        "required": ["contact_id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn contact_next_step(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "contact_id")?;
    forward_get(st, ctx, &format!("v1/next-steps/contact/{id}")).await
}

fn generate_contact_next_step_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_generate_contact_next_step",
        "WRITE. Make (or reuse) the ONE next-step suggestion for a contact: it reads ONLY that \
         contact's records in this workspace, saves ONE suggestion with its reason, and drafts a \
         message as a DRAFT in the approval queue. Sends nothing — a person approves it with \
         coreswift_approve_contact_next_step. Opening the box again with no new activity costs no \
         AI call; a contact who asked not to be contacted gets no suggestion.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "contact_id": { "type": "string", "description": "The contact's id." } },
        "required": ["contact_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn generate_contact_next_step(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let id = id_arg(args, "contact_id")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/next-steps/contact/{id}/generate"),
        json!({}),
    )
    .await
}

fn edit_contact_next_step_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_edit_contact_next_step",
        "WRITE. Edit the drafted message of a next-step suggestion (subject and/or body) while \
         nobody has approved it yet. An approved or dismissed suggestion cannot be rewritten. \
         Sends nothing.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "next_step_id": { "type": "string", "description": "The suggestion's id (from the box or coreswift_contact_next_step)." },
            "subject": { "type": "string", "description": "New subject line." },
            "body": { "type": "string", "description": "New message body." }
        },
        "required": ["next_step_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn edit_contact_next_step(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let id = id_arg(args, "next_step_id")?;
    let mut body = serde_json::Map::new();
    if let Some(s) = args.get("subject").and_then(Value::as_str) {
        body.insert("subject".to_string(), json!(s));
    }
    if let Some(b) = args.get("body").and_then(Value::as_str) {
        body.insert("body".to_string(), json!(b));
    }
    if body.is_empty() {
        return Err(ToolError::Invalid(
            "send subject and/or body — nothing to edit".to_string(),
        ));
    }
    forward(
        st,
        ctx,
        "PATCH",
        &format!("v1/next-steps/{id}"),
        Value::Object(body),
    )
    .await
}

fn approve_contact_next_step_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_approve_contact_next_step",
        "WRITE — SENDS. Approve the drafted message of a next-step suggestion and queue it to the \
         contact's email address through the workspace's one mail path (the same send door the \
         approval queue uses). The person holding the key IS the approver: nothing sends without \
         this call. Fails with a sentence when the suggestion has no email address to send to.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "next_step_id": { "type": "string", "description": "The suggestion's id." } },
        "required": ["next_step_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn approve_contact_next_step(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let id = id_arg(args, "next_step_id")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/next-steps/{id}/approve"),
        json!({}),
    )
    .await
}

fn dismiss_contact_next_step_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_dismiss_contact_next_step",
        "WRITE. Dismiss a next-step suggestion: its drafted message is declined in the approval \
         queue and the suggestion stays hidden until this contact has new activity.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "next_step_id": { "type": "string", "description": "The suggestion's id." },
            "reason": { "type": "string", "description": "Why it was dismissed (kept on the record)." }
        },
        "required": ["next_step_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn dismiss_contact_next_step(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let id = id_arg(args, "next_step_id")?;
    let body = match args.get("reason").and_then(Value::as_str) {
        Some(r) => json!({ "reason": r }),
        None => json!({}),
    };
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/next-steps/{id}/dismiss"),
        body,
    )
    .await
}

fn create_campaign_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_campaign",
        "WRITE. Create an email campaign as a DRAFT in this workspace, with optional steps. A step may \
         be an email (the default) or a text message (SMS). Nothing is \
         sent and nobody is enrolled: activating a campaign is a person's click in the console and is \
         refused on this door.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "description": { "type": "string" },
            "steps": {
                "type": "array",
                "description": "Optional steps, in order.",
                "items": {
                    "type": "object",
                    "properties": {
                        "template_name": { "type": "string" },
                        "subject": { "type": "string" },
                        "body": { "type": "string" },
                        "delay_days": { "type": "integer", "minimum": 0 },
                        "channel": {
                            "type": "string",
                            "enum": ["email", "sms"],
                            "description": "How this step is delivered. Omitted = email. sms sends body as a text to the contact's phone number; the subject is ignored."
                        }
                    },
                    "required": ["template_name", "body", "delay_days"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["name"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_campaign(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    required(args, "name")?;
    let payload = body(args, &["name", "description", "steps"]);
    forward(st, ctx, "POST", "campaigns", Value::Object(payload)).await
}

/// The fields a campaign PATCH accepts from this door. `status` is deliberately absent: activating
/// is a person's click in the console (the send arm is refused here in `api_proxy`).
const CAMPAIGN_UPDATE_FIELDS: [&str; 10] = [
    "name",
    "description",
    "enrol_on_deal_won",
    "review_url",
    "stop_on_booking",
    "enrol_on_booking",
    "enrol_on_no_show",
    "signature_id",
    "from_address",
    "from_name",
];

/// The fields a campaign-step edit accepts. Same vocabulary as `PATCH /campaigns/{id}/steps/{id}`.
const CAMPAIGN_STEP_FIELDS: [&str; 8] = [
    "template_name",
    "subject",
    "body",
    "delay_days",
    "step_order",
    "channel",
    "purpose",
    "branch_wait_hours",
];

fn update_campaign_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_campaign",
        "WRITE. Change fields on one campaign of this workspace. Only the fields you send change. \
         A campaign in another workspace answers not_found. Drafting and editing are allowed on \
         this door; activating it (which starts sending) is not — that is a person's click in the \
         console.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "The campaign id (a uuid) from coreswift_list_campaigns." },
            "name": { "type": "string" },
            "description": { "type": "string" },
            "enrol_on_deal_won": { "type": "boolean" },
            "review_url": { "type": "string" },
            "stop_on_booking": { "type": "boolean" },
            "enrol_on_booking": { "type": "boolean" },
            "enrol_on_no_show": { "type": "boolean" },
            "signature_id": { "type": "string" },
            "from_address": { "type": "string" },
            "from_name": { "type": "string" }
        },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn update_campaign(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    let map = body(args, &CAMPAIGN_UPDATE_FIELDS);
    if map.is_empty() {
        return Err(ToolError::Invalid(
            "name at least one field to change besides id".to_string(),
        ));
    }
    forward(
        st,
        ctx,
        "PATCH",
        &format!("campaigns/{id}"),
        Value::Object(map),
    )
    .await
}

fn update_campaign_step_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_campaign_step",
        "WRITE. Edit one step of a campaign after it was created: its wording (subject, body), \
         delivery channel, delay, order, purpose or decision-point wait. Only the fields you send \
         change; the updated step is returned and a read-back shows it. The step must belong to \
         the campaign named in campaign_id, and both must belong to this workspace.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "campaign_id": { "type": "string", "description": "The campaign id (a uuid) from coreswift_list_campaigns." },
            "step_id": { "type": "string", "description": "The step id from GET /api/campaigns/{id}." },
            "template_name": { "type": "string" },
            "subject": { "type": "string" },
            "body": { "type": "string" },
            "delay_days": { "type": "integer", "minimum": 0 },
            "step_order": { "type": "integer" },
            "channel": { "type": "string", "enum": ["email", "sms"] },
            "purpose": { "type": "string" },
            "branch_wait_hours": { "type": "integer" }
        },
        "required": ["campaign_id", "step_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn update_campaign_step(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let campaign_id = id_arg(args, "campaign_id")?;
    let step_id = id_arg(args, "step_id")?;
    let map = body(args, &CAMPAIGN_STEP_FIELDS);
    if map.is_empty() {
        return Err(ToolError::Invalid(
            "name at least one field to change besides campaign_id and step_id".to_string(),
        ));
    }
    forward(
        st,
        ctx,
        "PATCH",
        &format!("campaigns/{campaign_id}/steps/{step_id}"),
        Value::Object(map),
    )
    .await
}

// ── MONEY LEFT ON THE TABLE (kanban t_8b1f5c98) ──────────────────────────────────────────────

fn money_left_report_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_money_left_report",
        "The four groups of people this workspace is leaving money on, each person ONCE in the first \
         group that fits: 1 unpaid invoices (past the due date, the amount still owed), 2 open \
         quotes (sent and not accepted, or expired in the last 90 days, the quote total), 3 stalled \
         deals (open, no activity for 30 days, the deal value), 4 quiet leads (no activity for 60 \
         days and never bought). Each group carries its own total per currency — money owed and the \
         quiet-lead ESTIMATE are never added together. The estimate is shown only when the last 12 \
         months hold at least 10 won deals and 30 closed deals; below that only the count is given. \
         Nothing is sent.",
    )
    .schema(json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn money_left_report(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/money-left/report").await
}

fn money_left_follow_up_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_money_left_follow_up",
        "WRITE. \"Create follow-up\" for ONE person on the money-left report: writes ONE plain draft \
         into the Approvals queue (the Next Step agent) for that contact — nothing is sent until a \
         person presses Approve there. The person must be on the list right now under that group; a \
         do-not-contact person or a contact with no email address gets no draft and the answer says \
         why. Pressing it twice is ONE draft (the same draft is handed back).",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "contact_id": { "type": "string", "description": "The contact to draft the follow-up for." },
            "group": {
                "type": "string",
                "enum": ["unpaid_invoices", "open_quotes", "stalled_deals", "quiet_leads"],
                "description": "The group the person is listed under on the report."
            }
        },
        "required": ["contact_id", "group"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn money_left_follow_up(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let contact_id = id_arg(args, "contact_id")?;
    let group = required(args, "group")?;
    let mut obj = serde_json::Map::new();
    obj.insert("contact_id".to_string(), json!(contact_id));
    obj.insert("group".to_string(), json!(group));
    forward(
        st,
        ctx,
        "POST",
        "v1/money-left/follow-up",
        Value::Object(obj),
    )
    .await
}

// ── WIN-BACK BUILDER AND REPORT (kanban t_8b82d1c2, Card 9) ─────────────────────────────────

fn win_back_options_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_win_back_options",
        "READ. Step 3 and step 4 of the win-back builder: this account's win-back message templates \
         (id, code, name, editable steps with subject, body and wait days) and its live \
         IncentiveSwift offer campaigns (connected true/false, campaigns with id, name, url). \
         Nothing is written.",
    )
    .schema(json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn win_back_options(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/win-back/options").await
}

fn win_back_preview_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_win_back_preview",
        "READ. How many people match a win-back BEFORE it is saved. `audience` is past_customers \
         (bought before) or old_leads (never bought); `days` is the quiet period (30, 60, 90 or a \
         custom number). Quiet means no reply, click, booking, call or purchase in that period — \
         email opens do NOT count. Do-not-contact people, contacts with no email, and anyone with \
         an open deal, open ticket or upcoming booking are left out. `rule_id` (optional) also \
         applies the 180-day re-entry gap for that win-back.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "audience": { "type": "string", "enum": ["past_customers", "old_leads"] },
            "days": { "type": "integer", "minimum": 1, "maximum": 3650 },
            "rule_id": { "type": "string", "description": "Optional win-back rule id — applies its 180-day re-entry gap." }
        },
        "required": ["audience", "days"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn win_back_preview(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let audience = required(args, "audience")?;
    if !(audience == "past_customers" || audience == "old_leads") {
        return Err(ToolError::Invalid(
            "audience must be past_customers or old_leads".into(),
        ));
    }
    let days = args
        .get("days")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| ToolError::Invalid("days must be a whole number".into()))?;
    let mut path = format!("v1/win-back/preview?audience={audience}&days={days}");
    if let Some(rule_id) = args.get("rule_id").and_then(|v| v.as_str()) {
        let id = uuid::Uuid::parse_str(rule_id)
            .map_err(|_| ToolError::Invalid("rule_id must be a uuid".into()))?;
        path.push_str(&format!("&rule_id={id}"));
    }
    forward_get(st, ctx, &path).await
}

fn win_back_list_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_win_back_list",
        "READ. This account's win-back automations (draft or on): name, whether it is on, who it \
         is for, the quiet period, the offer (if any) and how many people have entered each.",
    )
    .schema(json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn win_back_list(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/win-back/rules").await
}

fn win_back_report_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_win_back_report",
        "READ. One win-back's report: people entered, replied, booked, bought and revenue (per \
         currency and per person), measured from the moment each person entered. Revenue counts \
         the same money the revenue report counts (a won deal's paid money or value, and a paid \
         invoice not on a won deal).",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "rule_id": { "type": "string", "description": "The win-back automation id." }
        },
        "required": ["rule_id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn win_back_report(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let rule_id = id_arg(args, "rule_id")?;
    forward_get(st, ctx, &format!("v1/win-back/rules/{rule_id}/report")).await
}

fn win_back_create_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_win_back_create",
        "WRITE. Build a win-back in four steps and save it as a NORMAL automation in DRAFT — \
         nothing sends until it is turned on in Rules. audience: past_customers or old_leads. days: \
         quiet period (30/60/90 or custom). offer_campaign_id: optional IncentiveSwift campaign id \
         (omit or 'none' for no offer). template_id: a win-back template from \
         coreswift_win_back_options; steps: optional edited messages [{subject, body, delay_days}] \
         — send steps to use your own edited copy instead of the template's. The preview count \
         comes from coreswift_win_back_preview. A person enters the same win-back at most once \
         every 180 days.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "audience": { "type": "string", "enum": ["past_customers", "old_leads"] },
            "days": { "type": "integer", "minimum": 1, "maximum": 3650 },
            "offer_campaign_id": { "type": "string", "description": "Optional IncentiveSwift campaign id, or 'none'." },
            "template_id": { "type": "string", "description": "A win-back template id from coreswift_win_back_options." },
            "steps": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "subject": { "type": "string" },
                        "body": { "type": "string" },
                        "delay_days": { "type": "integer", "minimum": 0, "maximum": 365 }
                    },
                    "required": ["subject", "body"]
                },
                "description": "Edited messages. Omit to use the template's steps unchanged."
            },
            "name": { "type": "string", "description": "Optional name; default names the audience and the quiet period." }
        },
        "required": ["audience", "days"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn win_back_create(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let mut obj = serde_json::Map::new();
    for key in ["audience", "offer_campaign_id", "template_id", "name"] {
        if let Some(v) = args.get(key).and_then(|v| v.as_str()) {
            obj.insert(key.to_string(), json!(v));
        }
    }
    if let Some(d) = args.get("days").and_then(|v| v.as_i64()) {
        obj.insert("days".to_string(), json!(d));
    }
    if let Some(steps) = args.get("steps").filter(|v| v.is_array()) {
        obj.insert("steps".to_string(), steps.clone());
    }
    forward(st, ctx, "POST", "v1/win-back/rules", Value::Object(obj)).await
}

fn win_back_run_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_win_back_run",
        "WRITE. Run one ACTIVE win-back's scan now: match its audience (same quiet definition and \
         exclusions as the preview), enter each not-yet-entered person and queue the messages \
         through the normal automation engine (stop rules and message cap apply). A draft is \
         refused — turn it on first. A person who entered the same win-back in the last 180 days \
         is skipped.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "rule_id": { "type": "string", "description": "The win-back automation id." }
        },
        "required": ["rule_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn win_back_run(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let rule_id = id_arg(args, "rule_id")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/win-back/rules/{rule_id}/run"),
        json!({}),
    )
    .await
}

// ── MESSAGE CAP (kanban t_3381e438) ──────────────────────────────────────────────────────────

fn message_cap_settings_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_message_cap_settings",
        "READ. This workspace's message cap: how many automated messages one contact may receive in \
         any 24 hours and in any 7 days (default 2 and 5), and the smaller text sub-cap inside that \
         total (default 1 marketing text a day and 3 a week). Service messages (appointment \
         reminders, receipts, renewal notices) and messages a person writes by hand never count.",
    )
    .schema(json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn message_cap_settings(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/message-cap/settings").await
}

fn update_message_cap_settings_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_message_cap_settings",
        "WRITE. Save this workspace's message cap: daily_max (messages per contact in 24 hours), \
         weekly_max (per contact in 7 days), sms_daily_max (marketing texts per contact in 24 \
         hours) and sms_weekly_max (marketing texts per contact in 7 days). Texts count inside the \
         overall total, so a text cap cannot be higher than the overall cap. Saves numbers only — \
         nothing is sent.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "daily_max": { "type": "integer", "minimum": 0 },
            "weekly_max": { "type": "integer", "minimum": 0 },
            "sms_daily_max": { "type": "integer", "minimum": 0 },
            "sms_weekly_max": { "type": "integer", "minimum": 0 }
        },
        "required": ["daily_max", "weekly_max", "sms_daily_max", "sms_weekly_max"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn update_message_cap_settings(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let mut obj = serde_json::Map::new();
    for key in ["daily_max", "weekly_max", "sms_daily_max", "sms_weekly_max"] {
        let v = args
            .get(key)
            .and_then(|v| v.as_i64())
            .ok_or_else(|| ToolError::Invalid(format!("{key} must be a whole number")))?;
        obj.insert(key.to_string(), json!(v));
    }
    forward(
        st,
        ctx,
        "PUT",
        "v1/message-cap/settings",
        Value::Object(obj),
    )
    .await
}

fn message_cap_held_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_message_cap_held",
        "READ. The messages the message cap is holding for this workspace (or one status of them): \
         who they were for, channel, automation, priority, why they are waiting and when the 7-day \
         wait runs out. A held message is sent when there is room (High priority first, then oldest \
         first), dropped when the contact replies or opts out, and skipped after 7 days.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "status": {
                "type": "string",
                "enum": ["held", "sent", "skipped", "dropped", "failed"],
                "description": "Optional filter. Absent = every status."
            },
            "contact_id": { "type": "string", "description": "Optional: one contact's held messages." }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn message_cap_held(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let mut query: Vec<String> = Vec::new();
    if let Some(status) = args.get("status").and_then(|v| v.as_str()) {
        query.push(format!("status={status}"));
    }
    if let Some(contact_id) = args.get("contact_id").and_then(|v| v.as_str()) {
        query.push(format!("contact_id={contact_id}"));
    }
    let path = if query.is_empty() {
        "v1/message-cap/held".to_string()
    } else {
        format!("v1/message-cap/held?{}", query.join("&"))
    };
    forward_get(st, ctx, &path).await
}

fn report_marketing_text_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_report_marketing_text",
        "WRITE. Report a marketing text (or email) that ANOTHER app of this fleet sent to a contact \
         of this workspace, so it counts toward the person's message cap here. Name the contact by \
         contact_id, email or phone. Recorded only — nothing is sent.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "contact_id": { "type": "string" },
            "email": { "type": "string" },
            "phone": { "type": "string" },
            "channel": { "type": "string", "enum": ["sms", "email"] },
            "source": { "type": "string", "description": "Which app sent it (default missedcallrespondr)." },
            "sent_at": { "type": "string", "description": "RFC 3339 date-time; absent = now." }
        },
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn report_marketing_text(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let mut obj = serde_json::Map::new();
    for key in [
        "contact_id",
        "email",
        "phone",
        "channel",
        "source",
        "sent_at",
    ] {
        if let Some(v) = args.get(key).and_then(|v| v.as_str()) {
            obj.insert(key.to_string(), json!(v));
        }
    }
    forward(st, ctx, "POST", "v1/message-cap/report", Value::Object(obj)).await
}

// ── QUOTES (kanban t_6adfc57b, Card 4) ────────────────────────────────────────────────────────

fn list_quotes_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_quotes",
        "READ. This workspace's quotes (newest version of each quote, newest first): number, \
         customer, status (draft, sent, viewed, accepted, declined, expired), total in whole \
         cents and its currency, the expiry date, and the customer link.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "status": {
                "type": "string",
                "enum": ["draft", "sent", "viewed", "accepted", "declined", "expired"],
                "description": "Optional filter."
            },
            "contact_id": { "type": "string", "description": "Optional: one contact's quotes." },
            "deal_id": { "type": "string", "description": "Optional: quotes on one deal." }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn list_quotes(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let mut query: Vec<String> = Vec::new();
    if let Some(v) = args.get("status").and_then(|v| v.as_str()) {
        query.push(format!("status={v}"));
    }
    if let Some(v) = args.get("contact_id").and_then(|v| v.as_str()) {
        query.push(format!("contact_id={v}"));
    }
    if let Some(v) = args.get("deal_id").and_then(|v| v.as_str()) {
        query.push(format!("deal_id={v}"));
    }
    let path = if query.is_empty() {
        "v1/quotes".to_string()
    } else {
        format!("v1/quotes?{}", query.join("&"))
    };
    forward_get(st, ctx, &path).await
}

fn get_quote_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_quote",
        "READ. One quote version in full: line items (quantity, unit price, line total), subtotal, \
         discount, tax rate the user entered (basis points), tax, total in whole cents, notes, \
         terms, expiry, status, every version of the quote, its event history, and the customer \
         link (the customer can accept, decline or ask a question on that page).",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string", "description": "The quote id (a uuid)." } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn get_quote(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward_get(st, ctx, &format!("v1/quotes/{id}")).await
}

fn list_products_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_products",
        "READ. This workspace's product catalogue (the gallery): each item with its group, type, \
         visibility, price display choice and price line, prices (one-time or recurring, with SKUs \
         and compare-at prices), options/variants, images, deliverable count, examples flag and \
         active state. Filter by group_id, item type, category, active and a search q. The same \
         book the console's Products gallery shows.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "group_id": { "type": "string", "description": "Only items in this product group." },
            "item_type": { "type": "string", "enum": ["product", "service", "software", "package"] },
            "category": { "type": "string" },
            "is_active": { "type": "boolean" },
            "include_examples": { "type": "boolean", "description": "false hides the Example rows." },
            "q": { "type": "string", "description": "Optional case-insensitive search." }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn list_products(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let mut parts: Vec<String> = Vec::new();
    for key in ["group_id", "item_type", "category", "q"] {
        if let Some(v) = args
            .get(key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            parts.push(format!("{key}={}", crate::mcp_door::url_encode(v)));
        }
    }
    for key in ["is_active", "include_examples"] {
        if let Some(v) = args.get(key).and_then(|v| v.as_bool()) {
            parts.push(format!("{key}={v}"));
        }
    }
    let path = if parts.is_empty() {
        "v1/products".to_string()
    } else {
        format!("v1/products?{}", parts.join("&"))
    };
    forward_get(st, ctx, &path).await
}

fn create_quote_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_quote",
        "WRITE. Create a DRAFT quote for a contact (and optionally a deal): line items (product_id \
         or a name, quantity, unit price in whole cents), discount in cents, the tax rate the user \
         entered as tax_rate_percent (never guessed), notes, terms, expiry in days (default 14) and \
         the stage an accepted quote moves the deal to (accepted_stage_id). The server calculates \
         every total. Nothing is sent — use coreswift_send_quote for that.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "contact_id": { "type": "string" },
            "deal_id": { "type": "string" },
            "notes": { "type": "string" },
            "terms": { "type": "string" },
            "expires_in_days": { "type": "integer", "minimum": 1, "maximum": 3650 },
            "currency": { "type": "string" },
            "discount_cents": { "type": "integer", "minimum": 0 },
            "tax_rate_percent": { "type": "number", "minimum": 0, "maximum": 100 },
            "accepted_stage_id": { "type": "string" },
            "items": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "product_id": { "type": "string" },
                        "name": { "type": "string" },
                        "description": { "type": "string" },
                        "quantity": { "type": "number", "minimum": 0.001 },
                        "unit_price_cents": { "type": "integer", "minimum": 0 }
                    },
                    "additionalProperties": false
                }
            }
        },
        "required": ["contact_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_quote(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    id_arg(args, "contact_id")?;
    forward(st, ctx, "POST", "v1/quotes", args.clone()).await
}

fn update_quote_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_quote",
        "WRITE. Edit a quote. A DRAFT is changed in place. A SENT quote is LOCKED: this creates the \
         next VERSION as a draft (same customer link) and the customer's link then shows the \
         newest version once it is sent. Same fields as coreswift_create_quote; send only what \
         changes.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "The quote id (a uuid)." },
            "contact_id": { "type": "string" },
            "deal_id": { "type": "string" },
            "notes": { "type": "string" },
            "terms": { "type": "string" },
            "expires_in_days": { "type": "integer", "minimum": 1, "maximum": 3650 },
            "currency": { "type": "string" },
            "discount_cents": { "type": "integer", "minimum": 0 },
            "tax_rate_percent": { "type": "number", "minimum": 0, "maximum": 100 },
            "accepted_stage_id": { "type": "string" },
            "items": { "type": "array" }
        },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn update_quote(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    let mut body = args.clone();
    if let Some(obj) = body.as_object_mut() {
        obj.remove("id");
    }
    forward(st, ctx, "PUT", &format!("v1/quotes/{id}"), body).await
}

fn send_quote_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_send_quote",
        "WRITE. Send a draft quote: locks it, records the sent time, starts the QuoteSent trigger \
         and returns the customer link (/q/<code>) the customer opens on their phone. Sending the \
         same quote again changes nothing.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string", "description": "The quote id (a uuid)." } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn send_quote(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward(st, ctx, "POST", &format!("v1/quotes/{id}/send"), json!({})).await
}

fn revise_quote_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_revise_quote",
        "WRITE. Start the next VERSION of a quote as a new draft (same root, same customer link, \
         same number): copies the items, discount, tax rate, notes, terms, deal and chosen stage; \
         the expiry is 14 days from now. Nothing is sent.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string", "description": "The quote id (a uuid)." } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn revise_quote(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/quotes/{id}/revise"),
        json!({}),
    )
    .await
}

// ── E-signatures (kanban t_f606caf8, Card 5) ────────────────────────────────────────────────────

fn list_esign_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_esign_documents",
        "READ. This workspace's signature requests (newest first): title, source (quote or \
         upload), status (draft/sent/signed/declined/void), signer name and email, the copy-to \
         address, due days, the signing link and the fingerprints. Optional filters: contact_id, \
         status.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "contact_id": { "type": "string", "description": "Optional: one contact's requests." },
            "status": { "type": "string", "enum": ["draft", "sent", "signed", "declined", "void"] },
            "limit": { "type": "integer", "minimum": 1, "maximum": 500 }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn list_esign(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let mut q: Vec<String> = Vec::new();
    if let Some(c) = args.get("contact_id").and_then(|v| v.as_str()) {
        q.push(format!("contact_id={c}"));
    }
    if let Some(s) = args.get("status").and_then(|v| v.as_str()) {
        q.push(format!("status={s}"));
    }
    if let Some(l) = args.get("limit").and_then(|v| v.as_i64()) {
        q.push(format!("limit={l}"));
    }
    let path = if q.is_empty() {
        "v1/esign".to_string()
    } else {
        format!("v1/esign?{}", q.join("&"))
    };
    forward_get(st, ctx, &path).await
}

fn get_esign_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_esign_document",
        "READ. One signature request in full: status, the signing record (signer name and email, \
         time, IP address, browser, document fingerprint, the consent wording that was shown), \
         the expiring download link, the signing link for the signer, and the quote it belongs to.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string", "description": "The signature request id (uuid)." } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn get_esign(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward_get(st, ctx, &format!("v1/esign/{id}")).await
}

fn verify_esign_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_verify_esign_document",
        "READ. Re-fingerprint the stored document (and the finished signed PDF) and compare with \
         the locked fingerprint and the signing record. `ok: false` means a stored file no longer \
         matches what was locked or signed.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string", "description": "The signature request id (uuid)." } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn verify_esign(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward_get(st, ctx, &format!("v1/esign/{id}/verify")).await
}

fn create_esign_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_esign_request",
        "WRITE. Create a DRAFT signature request for an uploaded PDF (base64 in pdf_base64, up \
         to 6 MB). Nothing is emailed until coreswift_send_esign_request. The PDF is stored \
         privately (R2) and fingerprinted once the request is sent.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "title": { "type": "string" },
            "contact_id": { "type": "string" },
            "signer_name": { "type": "string" },
            "signer_email": { "type": "string" },
            "copy_to_email": { "type": "string", "description": "The other side's copy address." },
            "message": { "type": "string" },
            "due_days": { "type": "integer", "minimum": 1, "maximum": 365 },
            "filename": { "type": "string" },
            "pdf_base64": { "type": "string", "description": "The PDF bytes, base64-encoded." }
        },
        "required": ["title", "signer_email", "pdf_base64"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_esign(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    forward(st, ctx, "POST", "v1/esign", args.clone()).await
}

fn create_esign_quote_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_quote_signature_request",
        "WRITE. Create AND send the signature request for a SENT quote (locks the quote's PDF, \
         fingerprints it, emails the signer the /sign link). A second call answers the same live \
         request. The quote is accepted when the signer signs.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "quote_id": { "type": "string" },
            "signer_email": { "type": "string" },
            "copy_to_email": { "type": "string" },
            "message": { "type": "string" },
            "due_days": { "type": "integer", "minimum": 1, "maximum": 365 }
        },
        "required": ["quote_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_esign_quote(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    id_arg(args, "quote_id")?;
    forward(st, ctx, "POST", "v1/esign/from-quote", args.clone()).await
}

fn send_esign_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_send_esign_request",
        "WRITE. Send a draft signature request: locks the document (its SHA-256 fingerprint is \
         frozen), emails the signer the signing link and fires EsignSent. A locked request can \
         never be edited — any change needs a new request.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string" } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn send_esign(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward(st, ctx, "POST", &format!("v1/esign/{id}/send"), json!({})).await
}

fn void_esign_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_void_esign_request",
        "WRITE. Withdraw a signature request. A SIGNED document cannot be withdrawn — its signing \
         record stays.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string" } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn void_esign(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward(st, ctx, "POST", &format!("v1/esign/{id}/void"), json!({})).await
}

// ── Invoices and payment links (kanban t_b921e0e6, Card 6) ──────────────────────────────────────

fn list_invoices_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_invoices",
        "READ. This workspace's invoices (newest first): invoice number, status (draft/sent/viewed/\
         partly_paid/paid/overdue/void/refunded), total, paid, balance, due date, the customer page \
         link and the contact. Optional filters: status, contact_id.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "status": { "type": "string", "enum": ["draft", "sent", "viewed", "partly_paid", "paid", "overdue", "void", "refunded"] },
            "contact_id": { "type": "string", "description": "Optional: one contact's invoices." }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn list_invoices(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let mut q: Vec<String> = Vec::new();
    if let Some(c) = args.get("status").and_then(|v| v.as_str()) {
        q.push(format!("status={c}"));
    }
    if let Some(c) = args.get("contact_id").and_then(|v| v.as_str()) {
        q.push(format!("contact_id={c}"));
    }
    let path = if q.is_empty() {
        "v1/invoices".to_string()
    } else {
        format!("v1/invoices?{}", q.join("&"))
    };
    forward_get(st, ctx, &path).await
}

fn get_invoice_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_invoice",
        "READ. One invoice in full: status, line items, totals, deposit, paid and refunded amounts, \
         balance, the customer pay page link, every payment (processor, cash, cheque), every event \
         and the contact.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string", "description": "The invoice id (uuid)." } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn get_invoice(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward_get(st, ctx, &format!("v1/invoices/{id}")).await
}

fn list_payment_links_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_payment_links",
        "READ. This workspace's shareable payment links: label, amount, checkout steps (1-3), \
         address collection (off/optional/required), expiry, use limit and count, the public URL \
         and whether the link is open or closed.",
    )
    .schema(json!({ "type": "object", "properties": {}, "additionalProperties": false }))
    .min_role(Role::ReadOnly)
}

async fn list_payment_links(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/invoices/payment-links").await
}

fn get_payment_link_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_payment_link",
        "READ. One payment link in full, with its public URL and whether it is open or closed.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string", "description": "The payment link id (uuid)." } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn get_payment_link(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward_get(st, ctx, &format!("v1/invoices/payment-links/{id}")).await
}

fn create_invoice_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_invoice",
        "WRITE. Create a DRAFT invoice for a contact: line items (name + unit_price_cents or a \
         product_id, optional quantity), optional discount, tax percent, due date (or due_in_days, \
         default 14) and an optional deposit (deposit_cents or deposit_percent). A coupon_code \
         from this workspace's code book sets the discount instead of discount_cents (the server \
         prices it; the two never stack). The server calculates every total. Nothing is emailed \
         until coreswift_send_invoice.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "contact_id": { "type": "string" },
            "deal_id": { "type": "string" },
            "currency": { "type": "string" },
            "discount_cents": { "type": "integer", "minimum": 0 },
            "coupon_code": { "type": "string", "description": "A discount code from this account." },
            "tax_rate_percent": { "type": "number", "minimum": 0 },
            "deposit_cents": { "type": "integer", "minimum": 0 },
            "deposit_percent": { "type": "number", "minimum": 0, "maximum": 100 },
            "due_in_days": { "type": "integer", "minimum": 0 },
            "due_date": { "type": "string", "description": "YYYY-MM-DD" },
            "notes": { "type": "string" },
            "terms": { "type": "string" },
            "items": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "product_id": { "type": "string" },
                        "name": { "type": "string" },
                        "description": { "type": "string" },
                        "quantity": { "type": "number" },
                        "unit_price_cents": { "type": "integer", "minimum": 0 }
                    }
                }
            }
        },
        "required": ["contact_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_invoice(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    forward(st, ctx, "POST", "v1/invoices", args.clone()).await
}

fn create_invoice_from_quote_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_invoice_from_quote",
        "WRITE. Create a DRAFT invoice from an ACCEPTED quote (same contact, deal, lines, discount, \
         tax and totals). One quote gets one live invoice.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "quote_id": { "type": "string" } },
        "required": ["quote_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_invoice_from_quote(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    id_arg(args, "quote_id")?;
    forward(st, ctx, "POST", "v1/invoices/from-quote", args.clone()).await
}

fn send_invoice_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_send_invoice",
        "WRITE. Send a draft invoice: locks it, opens the customer pay page (/i/<code>), emails the \
         customer the link and fires InvoiceSent. A sent invoice is locked — void it and create a \
         new one instead of editing it.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string" } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn send_invoice(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/invoices/{id}/send"),
        json!({}),
    )
    .await
}

fn void_invoice_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_void_invoice",
        "WRITE. Void a sent invoice instead of deleting it (an open hosted charge is expired). An \
         invoice with money against it cannot be voided — record a refund instead.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "id": { "type": "string" },
            "reason": { "type": "string" }
        },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn void_invoice(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    let body = json!({ "reason": args.get("reason").cloned().unwrap_or(Value::Null) });
    forward(st, ctx, "POST", &format!("v1/invoices/{id}/void"), body).await
}

fn record_invoice_payment_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_record_invoice_payment",
        "WRITE. Record a cash, cheque or other payment against a sent invoice (amount defaults to \
         the balance). The invoice moves to Partly paid or Paid, the revenue row is written once \
         and InvoicePaid / InvoicePartlyPaid fire. Card payments are never recorded here — the \
         customer enters their card on the processor's hosted page.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "id": { "type": "string" },
            "amount_cents": { "type": "integer", "minimum": 1 },
            "kind": { "type": "string", "enum": ["cash", "cheque", "other"] },
            "note": { "type": "string" }
        },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn record_invoice_payment(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    let mut body = args.clone();
    if let Some(o) = body.as_object_mut() {
        o.remove("id");
    }
    forward(st, ctx, "POST", &format!("v1/invoices/{id}/payments"), body).await
}

fn refund_invoice_payment_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_refund_invoice_payment",
        "WRITE. Refund a payment on an invoice (the latest completed payment when payment_id is \
         omitted; the full refundable amount when amount_cents is omitted). A card refund is sent \
         to the processor first, then the invoice and the revenue report drop.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "id": { "type": "string" },
            "payment_id": { "type": "string" },
            "amount_cents": { "type": "integer", "minimum": 1 },
            "reason": { "type": "string" }
        },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn refund_invoice_payment(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    let mut body = args.clone();
    if let Some(o) = body.as_object_mut() {
        o.remove("id");
    }
    forward(st, ctx, "POST", &format!("v1/invoices/{id}/refund"), body).await
}

fn create_payment_link_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_payment_link",
        "WRITE. Create a shareable checkout link: a product (product_id) or a custom label + \
         amount_cents, checkout_steps 1-3, address_mode off/optional/required, optional expiry \
         (expires_in_days) and use limit, and the link's own attribution (utm_source/utm_medium/\
         utm_campaign/page_label). Answers the public URL.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "label": { "type": "string" },
            "description": { "type": "string" },
            "product_id": { "type": "string" },
            "amount_cents": { "type": "integer", "minimum": 1 },
            "currency": { "type": "string" },
            "checkout_steps": { "type": "integer", "minimum": 1, "maximum": 3 },
            "address_mode": { "type": "string", "enum": ["off", "optional", "required"] },
            "expires_in_days": { "type": "integer", "minimum": 1 },
            "max_uses": { "type": "integer", "minimum": 1 },
            "utm_source": { "type": "string" },
            "utm_medium": { "type": "string" },
            "utm_campaign": { "type": "string" },
            "page_label": { "type": "string" }
        },
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_payment_link(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    forward(st, ctx, "POST", "v1/invoices/payment-links", args.clone()).await
}

fn update_payment_link_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_payment_link",
        "WRITE. Change a payment link: label, description, steps, address_mode, expiry, use limit, \
         the active switch (is_active false closes the link) and its attribution. A link that has \
         already been paid keeps its amount.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "id": { "type": "string" },
            "label": { "type": "string" },
            "description": { "type": "string" },
            "checkout_steps": { "type": "integer", "minimum": 1, "maximum": 3 },
            "address_mode": { "type": "string", "enum": ["off", "optional", "required"] },
            "expires_in_days": { "type": "integer", "minimum": 1 },
            "max_uses": { "type": "integer", "minimum": 1 },
            "is_active": { "type": "boolean" },
            "utm_source": { "type": "string" },
            "utm_medium": { "type": "string" },
            "utm_campaign": { "type": "string" },
            "page_label": { "type": "string" }
        },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn update_payment_link(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    let mut body = args.clone();
    if let Some(o) = body.as_object_mut() {
        o.remove("id");
    }
    forward(
        st,
        ctx,
        "PUT",
        &format!("v1/invoices/payment-links/{id}"),
        body,
    )
    .await
}

// ── Discount codes (kanban t_c90937c7, Card 6B) ─────────────────────────────────────────────────

fn list_coupons_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_coupons",
        "READ. This workspace's discount codes (newest first): the code, percent off or amount \
         off, the product it is restricted to (when set), the total use limit and count, the \
         per-buyer limit, the expiry date, the on/off switch and whether it is active, expired or \
         used up.",
    )
    .schema(json!({ "type": "object", "properties": {}, "additionalProperties": false }))
    .min_role(Role::ReadOnly)
}

async fn list_coupons(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/invoices/coupons").await
}

fn get_coupon_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_coupon",
        "READ. One discount code in full: the code, the discount, the limits, the expiry, the \
         use count and its state.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string", "description": "The discount code's id (uuid)." } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn get_coupon(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward_get(st, ctx, &format!("v1/invoices/coupons/{id}")).await
}

fn create_coupon_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_coupon",
        "WRITE. Create a discount code for this workspace: a code (2-32 letters/numbers/dashes), \
         kind 'percent' with percent (1-99) or kind 'amount' with amount_cents, an optional \
         product_id the code is restricted to, optional max_uses (total), max_uses_per_buyer, an \
         expiry (expires_at 'YYYY-MM-DD' or expires_in_days) and is_active. The code is unique in \
         this workspace and never works in another account. Apply it by putting the code in \
         coreswift_create_invoice's coupon_code, or let the buyer type it on the payment link.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "code": { "type": "string" },
            "description": { "type": "string" },
            "kind": { "type": "string", "enum": ["percent", "amount"] },
            "percent": { "type": "number", "minimum": 1, "maximum": 99 },
            "amount_cents": { "type": "integer", "minimum": 1 },
            "product_id": { "type": "string" },
            "currency": { "type": "string" },
            "max_uses": { "type": "integer", "minimum": 1 },
            "max_uses_per_buyer": { "type": "integer", "minimum": 1 },
            "expires_at": { "type": "string", "description": "YYYY-MM-DD" },
            "expires_in_days": { "type": "integer", "minimum": 1 },
            "is_active": { "type": "boolean" }
        },
        "required": ["code"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_coupon(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    forward(st, ctx, "POST", "v1/invoices/coupons", args.clone()).await
}

fn update_coupon_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_coupon",
        "WRITE. Change a discount code: the code itself, description, percent or amount, the \
         product restriction (null clears it), max_uses, max_uses_per_buyer, the expiry \
         (null clears it) and the on/off switch (is_active false switches the code off — a used \
         code is switched off, never deleted).",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "id": { "type": "string" },
            "code": { "type": "string" },
            "description": { "type": "string" },
            "kind": { "type": "string", "enum": ["percent", "amount"] },
            "percent": { "type": "number", "minimum": 1, "maximum": 99 },
            "amount_cents": { "type": "integer", "minimum": 1 },
            "product_id": { "type": ["string", "null"] },
            "currency": { "type": "string" },
            "max_uses": { "type": ["integer", "null"], "minimum": 1 },
            "max_uses_per_buyer": { "type": ["integer", "null"], "minimum": 1 },
            "expires_at": { "type": ["string", "null"], "description": "YYYY-MM-DD or null" },
            "expires_in_days": { "type": "integer", "minimum": 1 },
            "is_active": { "type": "boolean" }
        },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn update_coupon(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    let mut body = args.clone();
    if let Some(o) = body.as_object_mut() {
        o.remove("id");
    }
    forward(st, ctx, "PUT", &format!("v1/invoices/coupons/{id}"), body).await
}

// ── Order bumps and one-click upsells (kanban t_2cfbb71f, Card 6C) ─────────────────────────────

fn list_offers_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_checkout_offers",
        "READ. This workspace's checkout offers: each order bump (a tick-box on a payment link's \
         checkout, added to the same charge) and one-click upsell (offered after the payment, on \
         the card the buyer already used), with its link, its copy, its price and its on/off \
         switch.",
    )
    .schema(json!({ "type": "object", "properties": {}, "additionalProperties": false }))
    .min_role(Role::ReadOnly)
}

async fn list_offers(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/invoices/offers").await
}

fn get_offer_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_checkout_offer",
        "READ. One checkout offer in full: the payment link it sits on, bump or upsell, the copy, \
         the price, the button and decline labels and the on/off switch.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string", "description": "The offer's id (uuid)." } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn get_offer(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward_get(st, ctx, &format!("v1/invoices/offers/{id}")).await
}

fn create_offer_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_checkout_offer",
        "WRITE. Create an offer on a payment link: kind 'bump' (a tick-box on the checkout pay \
         step — ticking it adds the item to the same single charge) or 'upsell' (a one-click \
         offer after the payment succeeded, charged to the card the buyer already used), with \
         the link id, its own title, description, price_cents, button_label, decline_label and \
         position. A bump line and an accepted upsell each get their own purchase row, tied to \
         the buyer and the original purchase.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "payment_link_id": { "type": "string", "description": "The payment link's id (uuid)." },
            "kind": { "type": "string", "enum": ["bump", "upsell"] },
            "title": { "type": "string", "description": "The offer's own copy, e.g. 'Add the printed version'." },
            "description": { "type": "string" },
            "price_cents": { "type": "integer", "minimum": 1 },
            "product_id": { "type": "string" },
            "button_label": { "type": "string" },
            "decline_label": { "type": "string" },
            "position": { "type": "integer" },
            "is_active": { "type": "boolean" }
        },
        "required": ["payment_link_id", "kind", "title", "price_cents"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_offer(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    forward(st, ctx, "POST", "v1/invoices/offers", args.clone()).await
}

fn update_offer_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_checkout_offer",
        "WRITE. Change a checkout offer: its title, description, price_cents, product_id, \
         button_label, decline_label, position and the on/off switch (is_active false switches \
         it off — an offer a buyer already saw is switched off, never deleted). A bump cannot \
         become an upsell.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "id": { "type": "string" },
            "title": { "type": "string" },
            "description": { "type": ["string", "null"] },
            "price_cents": { "type": "integer", "minimum": 1 },
            "product_id": { "type": ["string", "null"] },
            "button_label": { "type": ["string", "null"] },
            "decline_label": { "type": ["string", "null"] },
            "position": { "type": "integer" },
            "is_active": { "type": "boolean" }
        },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn update_offer(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    let mut body = args.clone();
    if let Some(o) = body.as_object_mut() {
        o.remove("id");
    }
    forward(st, ctx, "PUT", &format!("v1/invoices/offers/{id}"), body).await
}

// ── The affiliate program (kanban t_7ed58583, Card 6E) ──────────────────────────────────────────

fn list_affiliates_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_affiliates",
        "READ. This workspace's affiliates: each partner's code, tracked link, rate (percent of \
         the money collected or a fixed amount per sale), clicks, credited sales and what is owed.",
    )
    .schema(json!({ "type": "object", "properties": {}, "additionalProperties": false }))
    .min_role(Role::ReadOnly)
}

async fn list_affiliates(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/invoices/affiliates").await
}

fn get_affiliate_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_affiliate",
        "READ. One affiliate in full: code, link, rate, contact address, switch, and the totals \
         owed, pending and paid.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string", "description": "The affiliate's id (uuid)." } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn get_affiliate(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward_get(st, ctx, &format!("v1/invoices/affiliates/{id}")).await
}

fn create_affiliate_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_affiliate",
        "WRITE. Add an affiliate to this workspace: name, optional code (a short uppercase code \
         for /a/<CODE>; one is minted when absent), email and phone (used to refuse a self-purchase), \
         the rate — commission_kind 'percent' with commission_bp (2000 = 20%) or 'amount' with \
         commission_amount_cents per sale — and an optional target_url the link sends visitors to.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "code": { "type": "string" },
            "email": { "type": "string" },
            "phone": { "type": "string" },
            "commission_kind": { "type": "string", "enum": ["percent", "amount"] },
            "commission_bp": { "type": "integer" },
            "commission_amount_cents": { "type": "integer" },
            "currency": { "type": "string" },
            "target_url": { "type": "string" },
            "is_active": { "type": "boolean" }
        },
        "required": ["name"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_affiliate(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    forward(st, ctx, "POST", "v1/invoices/affiliates", args.clone()).await
}

fn update_affiliate_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_affiliate",
        "WRITE. Change an affiliate: name, code, email, phone, rate (commission_kind plus \
         commission_bp or commission_amount_cents), target_url and the on/off switch (is_active \
         false stops new attributions; credited sales stand).",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "id": { "type": "string" },
            "name": { "type": "string" },
            "code": { "type": "string" },
            "email": { "type": "string" },
            "phone": { "type": "string" },
            "commission_kind": { "type": "string", "enum": ["percent", "amount"] },
            "commission_bp": { "type": "integer" },
            "commission_amount_cents": { "type": "integer" },
            "target_url": { "type": "string" },
            "is_active": { "type": "boolean" }
        },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn update_affiliate(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    let mut body = args.clone();
    if let Some(o) = body.as_object_mut() {
        o.remove("id");
    }
    forward(
        st,
        ctx,
        "PUT",
        &format!("v1/invoices/affiliates/{id}"),
        body,
    )
    .await
}

fn list_affiliate_payouts_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_affiliate_payouts",
        "READ. The payout view: what is owed to each affiliate (the sum of approved commissions, \
         net of refunds), the minimum payout threshold, the ledger's approved total, and every \
         payout already recorded with its reference.",
    )
    .schema(json!({ "type": "object", "properties": {}, "additionalProperties": false }))
    .min_role(Role::ReadOnly)
}

async fn list_affiliate_payouts(
    st: &AppState,
    ctx: &Ctx,
    _args: &Value,
) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/invoices/affiliates/payouts").await
}

fn approve_affiliate_commission_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_approve_affiliate_commission",
        "WRITE. Approve one pending affiliate commission so it becomes payable (pending -> \
         approved). A refunded or self-purchase row cannot be approved.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string", "description": "The commission's id (uuid)." } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn approve_affiliate_commission(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/invoices/affiliates/commissions/{id}/approve"),
        json!({}),
    )
    .await
}

fn mark_affiliate_payout_paid_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_mark_affiliate_payout_paid",
        "WRITE. Record that an affiliate was paid: every APPROVED commission of that affiliate \
         (net of refunds) becomes paid under one payout with the reference the money was sent by. \
         Refused when the approved total is zero or below the workspace's minimum payout. \
         CoreSwift records the payout; it does not move the money.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "affiliate_id": { "type": "string" },
            "reference": { "type": "string", "description": "Bank transfer, check number or payment id." },
            "note": { "type": "string" }
        },
        "required": ["affiliate_id", "reference"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn mark_affiliate_payout_paid(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    forward(
        st,
        ctx,
        "POST",
        "v1/invoices/affiliates/payouts",
        args.clone(),
    )
    .await
}

// ── Digital delivery (kanban t_134285b1, Card 6F) ────────────────────────────────────────────────

fn list_deliverables_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_deliverables",
        "READ. Every product of this workspace with its digital delivery: whether it is switched on, \
         whether the files sit behind the private download page, the buyer's next-step sentence, and \
         each attached file (name, size) or link.",
    )
    .schema(json!({ "type": "object", "properties": {}, "additionalProperties": false }))
    .min_role(Role::ReadOnly)
}

async fn list_deliverables(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/invoices/deliverables").await
}

fn list_deliveries_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_deliveries",
        "READ. Every purchase that carries a digital delivery, newest first: the buyer, the \
         invoice and what was paid, the products delivered, how many times a file was opened, \
         and whether the download access is active or revoked.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "status": { "type": "string", "enum": ["active", "revoked"],
                        "description": "Only deliveries with this access status." }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn list_deliveries(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let status = args
        .get("status")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let path = match status {
        Some(s) => format!("v1/invoices/deliveries?status={}", s.replace(' ', "%20")),
        None => "v1/invoices/deliveries".to_string(),
    };
    forward_get(st, ctx, &path).await
}

fn get_delivery_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_delivery",
        "READ. One purchase's digital delivery in full: its private download page address, the \
         files the buyer can reach, the one-time receipt status and every download click.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string", "description": "The delivery's id (uuid)." } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn get_delivery(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward_get(st, ctx, &format!("v1/invoices/deliveries/{id}")).await
}

fn save_product_delivery_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_save_product_delivery",
        "WRITE. Set one product's digital delivery: enabled (a paid invoice carrying this product \
         gets download access), gate_page (true = the buyer must open their private download page; \
         false = the files are also listed on the thank-you page), and next_step — the 'what \
         happens next' sentence the buyer reads. Files are uploaded from the console; a link is \
         added with coreswift_add_product_deliverable_link.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "product_id": { "type": "string" },
            "enabled": { "type": "boolean" },
            "gate_page": { "type": "boolean" },
            "next_step": { "type": "string" }
        },
        "required": ["product_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn save_product_delivery(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let pid = id_arg(args, "product_id")?;
    let mut body = args.clone();
    if let Some(o) = body.as_object_mut() {
        o.remove("product_id");
    }
    forward(
        st,
        ctx,
        "PUT",
        &format!("v1/invoices/deliverables/{pid}"),
        body,
    )
    .await
}

fn add_product_deliverable_link_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_add_product_deliverable_link",
        "WRITE. Attach a LINK deliverable (the next step: a course, a booking page, a file hosted \
         elsewhere) to a product's digital delivery. The buyer reaches it through their private \
         download page, never from a public address.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "product_id": { "type": "string" },
            "title": { "type": "string" },
            "url": { "type": "string", "description": "Full web address, https:// or http://." }
        },
        "required": ["product_id", "url"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn add_product_deliverable_link(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let pid = id_arg(args, "product_id")?;
    let mut body = args.clone();
    if let Some(o) = body.as_object_mut() {
        o.remove("product_id");
    }
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/invoices/deliverables/{pid}/links"),
        body,
    )
    .await
}

fn revoke_delivery_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_revoke_delivery",
        "WRITE. End one purchase's download access now: the buyer's private page and every file \
         link stop working (410). Used when a partial refund or a dispute should still cut the \
         buyer off; a full refund revokes automatically.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "The delivery's id (uuid)." },
            "reason": { "type": "string" }
        },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn revoke_delivery(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    let mut body = args.clone();
    if let Some(o) = body.as_object_mut() {
        o.remove("id");
    }
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/invoices/deliveries/{id}/revoke"),
        body,
    )
    .await
}

fn restore_delivery_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_restore_delivery",
        "WRITE. Put back a download access the seller revoked (the purchase was not fully \
         refunded). Refused in words when the purchase was refunded in full — there is nothing to \
         restore then.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string", "description": "The delivery's id (uuid)." } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn restore_delivery(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/invoices/deliveries/{id}/restore"),
        json!({}),
    )
    .await
}

fn resend_delivery_receipt_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_resend_delivery_receipt",
        "WRITE. Mail this purchase's receipt again — with the same private download link — to the \
         buyer's address on file. For a buyer who lost the email.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string", "description": "The delivery's id (uuid)." } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn resend_delivery_receipt(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/invoices/deliveries/{id}/resend"),
        json!({}),
    )
    .await
}

// ── PRODUCT CATALOGUE (kanban t_f7f2e9da, Card 13) ──────────────────────────────────────────────

fn get_product_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_product",
        "READ. One catalogue item in full: its fields, prices, options/variants, images, \
         deliverables, bumps/upsells, restricted coupons, payment links, and its group.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "product_id": { "type": "string" } },
        "required": ["product_id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn get_product(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "product_id")?;
    forward_get(st, ctx, &format!("v1/products/{id}")).await
}

fn list_product_groups_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_product_groups",
        "READ. The account's product groups (newsletter / brand / company line), each with its item \
         counts. Every product belongs to exactly one group.",
    )
    .schema(json!({ "type": "object", "properties": {}, "additionalProperties": false }))
    .min_role(Role::ReadOnly)
}

async fn list_product_groups(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/products/groups").await
}

fn product_report_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_product_report",
        "READ. One item's report: public page views, quotes that include it, paid sales, revenue \
         in whole cents (net of refunds) and refunded sale count.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "product_id": { "type": "string" } },
        "required": ["product_id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn product_report(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "product_id")?;
    forward_get(st, ctx, &format!("v1/products/{id}/report")).await
}

fn product_revenue_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_product_revenue",
        "READ. The revenue ledger grouped by product group (newsletter / brand): each group's \
         paid revenue in whole cents with its per-product lines, read from the purchases rows. \
         Optional group_id narrows it to one group. Example rows never count.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "group_id": { "type": "string" },
            "product_id": { "type": "string" }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn product_revenue(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(v) = args
        .get("group_id")
        .and_then(|v| v.as_str())
        .filter(|v| !v.trim().is_empty())
    {
        parts.push(format!("group_id={}", crate::mcp_door::url_encode(v)));
    }
    if let Some(v) = args
        .get("product_id")
        .and_then(|v| v.as_str())
        .filter(|v| !v.trim().is_empty())
    {
        parts.push(format!("product_id={}", crate::mcp_door::url_encode(v)));
    }
    let path = if parts.is_empty() {
        "v1/products/revenue".to_string()
    } else {
        format!("v1/products/revenue?{}", parts.join("&"))
    };
    forward_get(st, ctx, &path).await
}

fn create_product_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_product",
        "WRITE. Add a catalogue item: name (required), description, sku, category, item_type \
         (product/service/software/package), visibility (public/private/internal), price_cents in \
         whole cents, interval (one_off/weekly/monthly/quarterly/yearly), currency, price_display \
         (amount/from/start_free/quote), button_label, interest_tag, after_purchase_flow, addons, \
         suggest_next_product_id, group_id, image_url, the per-item affiliate_commission_bp and \
         stock_remaining (how many are left; null = unlimited). No group_id = the account's default \
         group.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "description": { "type": "string" },
            "sku": { "type": "string" },
            "category": { "type": "string" },
            "item_type": { "type": "string", "enum": ["product", "service", "software", "package"] },
            "visibility": { "type": "string", "enum": ["public", "private", "internal"] },
            "tax_note": { "type": "string" },
            "price_cents": { "type": "integer", "minimum": 0 },
            "interval": { "type": "string", "enum": ["one_off", "weekly", "monthly", "quarterly", "yearly"] },
            "currency": { "type": "string" },
            "price_display": { "type": "string", "enum": ["amount", "from", "start_free", "quote"] },
            "button_label": { "type": "string" },
            "interest_tag": { "type": "string" },
            "after_purchase_flow": { "type": "string" },
            "addons": { "type": "string" },
            "suggest_next_product_id": { "type": "string" },
            "group_id": { "type": "string" },
            "image_url": { "type": "string" },
            "affiliate_commission_bp": { "type": "integer", "minimum": 1, "maximum": 9000 },
            "stock_remaining": { "type": ["integer", "null"], "minimum": 0 }
        },
        "required": ["name"],
        "additionalProperties": true
    }))
    .min_role(Role::Workspace)
}

async fn create_product(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    forward(st, ctx, "POST", "v1/products", args.clone()).await
}

fn update_product_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_product",
        "WRITE. Change a catalogue item (any of the create fields). Send is_active=false to ARCHIVE \
         it (new checkouts stop; purchases and subscriptions keep working) or true to unarchive. \
         Changing group_id is refused once the item has purchases or subscriptions. Editing an \
         Example row makes it a real item. stock_remaining sets how many are left (null clears the \
         limit); each checkout holds one unit.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "product_id": { "type": "string" },
            "name": { "type": "string" },
            "description": { "type": "string" },
            "sku": { "type": "string" },
            "category": { "type": "string" },
            "item_type": { "type": "string", "enum": ["product", "service", "software", "package"] },
            "visibility": { "type": "string", "enum": ["public", "private", "internal"] },
            "is_active": { "type": "boolean" },
            "price_cents": { "type": "integer", "minimum": 0 },
            "interval": { "type": "string", "enum": ["one_off", "weekly", "monthly", "quarterly", "yearly"] },
            "price_display": { "type": "string", "enum": ["amount", "from", "start_free", "quote"] },
            "button_label": { "type": "string" },
            "interest_tag": { "type": "string" },
            "after_purchase_flow": { "type": "string" },
            "addons": { "type": "string" },
            "suggest_next_product_id": { "type": "string" },
            "group_id": { "type": "string" },
            "affiliate_commission_bp": { "type": "integer", "minimum": 1, "maximum": 9000 },
            "stock_remaining": { "type": ["integer", "null"], "minimum": 0 }
        },
        "required": ["product_id"],
        "additionalProperties": true
    }))
    .min_role(Role::Workspace)
}

async fn update_product(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let pid = id_arg(args, "product_id")?;
    let mut body = args.clone();
    if let Some(o) = body.as_object_mut() {
        o.remove("product_id");
    }
    forward(st, ctx, "PATCH", &format!("v1/products/{pid}"), body).await
}

fn add_product_price_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_add_product_price",
        "WRITE. Add a price to a catalogue item: label, interval (one_off/weekly/monthly/quarterly/\
         yearly), amount_cents in whole cents, optional compare_at_cents (must be higher), sku. \
         A second price is how one item sells one-time and monthly at once.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "product_id": { "type": "string" },
            "label": { "type": "string" },
            "interval": { "type": "string", "enum": ["one_off", "weekly", "monthly", "quarterly", "yearly"] },
            "amount_cents": { "type": "integer", "minimum": 0 },
            "compare_at_cents": { "type": "integer", "minimum": 1 },
            "sku": { "type": "string" },
            "currency": { "type": "string" }
        },
        "required": ["product_id", "amount_cents"],
        "additionalProperties": true
    }))
    .min_role(Role::Workspace)
}

async fn add_product_price(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let pid = id_arg(args, "product_id")?;
    let mut body = args.clone();
    if let Some(o) = body.as_object_mut() {
        o.remove("product_id");
    }
    forward(st, ctx, "POST", &format!("v1/products/{pid}/prices"), body).await
}

fn add_product_variant_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_add_product_variant",
        "WRITE. Add an option (size / seats / tier) to a catalogue item: option_name (e.g. Size), \
         label (e.g. Large), optional sku, optional amount_cents (its own price; omit = the price's \
         amount) and optional price_id it belongs to.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "product_id": { "type": "string" },
            "option_name": { "type": "string" },
            "label": { "type": "string" },
            "sku": { "type": "string" },
            "amount_cents": { "type": "integer", "minimum": 0 },
            "price_id": { "type": "string" }
        },
        "required": ["product_id", "option_name", "label"],
        "additionalProperties": true
    }))
    .min_role(Role::Workspace)
}

async fn add_product_variant(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let pid = id_arg(args, "product_id")?;
    let mut body = args.clone();
    if let Some(o) = body.as_object_mut() {
        o.remove("product_id");
    }
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/products/{pid}/variants"),
        body,
    )
    .await
}

fn add_product_image_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_add_product_image",
        "WRITE. Add an image to a catalogue item: url (an https:// address or a published media \
         library link /api/public/media/<id> of this account), optional alt, is_cover.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "product_id": { "type": "string" },
            "url": { "type": "string" },
            "alt": { "type": "string" },
            "is_cover": { "type": "boolean" }
        },
        "required": ["product_id", "url"],
        "additionalProperties": true
    }))
    .min_role(Role::Workspace)
}

async fn add_product_image(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let pid = id_arg(args, "product_id")?;
    let mut body = args.clone();
    if let Some(o) = body.as_object_mut() {
        o.remove("product_id");
    }
    forward(st, ctx, "POST", &format!("v1/products/{pid}/images"), body).await
}

fn create_product_group_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_product_group",
        "WRITE. Add a product group (a newsletter, brand or company line): name required, optional \
         description, colour and position. Every product belongs to exactly one group, and a \
         product name is unique inside a group, not across groups.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "description": { "type": "string" },
            "colour": { "type": "string" },
            "position": { "type": "integer" }
        },
        "required": ["name"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_product_group(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    forward(st, ctx, "POST", "v1/products/groups", args.clone()).await
}

fn create_product_payment_link_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_product_payment_link",
        "WRITE. Mint a payment link for ONE price of a catalogue item (and an optional option). \
         The server sets the amount from the stored price row — never a supplied amount. Refused \
         when the item is archived or internal. Returns the link's public_url (/buy/<code>).",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "product_id": { "type": "string" },
            "price_id": { "type": "string", "description": "Which price; omitted = the first active price." },
            "variant_id": { "type": "string" },
            "checkout_steps": { "type": "integer", "minimum": 1, "maximum": 3 }
        },
        "required": ["product_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_product_payment_link(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let pid = id_arg(args, "product_id")?;
    let mut body = args.clone();
    if let Some(o) = body.as_object_mut() {
        o.remove("product_id");
    }
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/products/{pid}/payment-links"),
        body,
    )
    .await
}

// ── Subscriptions and renewal reminders (kanban t_80381fca, Card 15) ──────────────────────────

fn list_subscriptions_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_subscriptions",
        "READ. This workspace's subscriptions (newest first): plan, amount, interval, status \
         (Trial / Active / Past due / Paused / Canceling / Canceled), renewal date, the card on \
         file, the customer's page link and the report numbers (active, monthly recurring \
         revenue, new, canceled, recovered payments). Optional filters: status, q (plan or \
         customer name/email).",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "status": { "type": "string", "enum": ["trialing", "active", "past_due", "paused", "canceling", "canceled"] },
            "q": { "type": "string" }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn list_subscriptions(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let mut q: Vec<String> = Vec::new();
    if let Some(s) = args.get("status").and_then(|v| v.as_str()) {
        q.push(format!("status={}", super::url_encode(s)));
    }
    if let Some(s) = args.get("q").and_then(|v| v.as_str()) {
        q.push(format!("q={}", super::url_encode(s)));
    }
    let path = if q.is_empty() {
        "v1/subscriptions".to_string()
    } else {
        format!("v1/subscriptions?{}", q.join("&"))
    };
    forward_get(st, ctx, &path).await
}

fn get_subscription_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_subscription",
        "READ. One subscription in full: the record, every reminder/notice scheduled or sent (the \
         legal record: kind, when, to whom, the exact subject and body), every renewal charge \
         attempt (with idempotency key and outcome) and the terms the customer accepted.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string", "description": "The subscription id (uuid)." } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn get_subscription(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward_get(st, ctx, &format!("v1/subscriptions/{id}")).await
}

fn subscription_report_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_subscription_report",
        "READ. The subscriptions report: active subscriptions, monthly recurring revenue, new \
         (last 30 days), canceled (last 30 days), recovered payments, plus whether auto-renewal \
         is live for this workspace.",
    )
    .schema(json!({ "type": "object", "properties": {}, "additionalProperties": false }))
    .min_role(Role::ReadOnly)
}

async fn subscription_report(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/subscriptions/report").await
}

fn set_subscription_retention_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_set_subscription_retention",
        "WRITE. Switch one keeping-them item on or off for this workspace: first_30_days, \
         monthly_results, risk_alert, gift_6_month or gift_12_month. They start in DRAFT (off) \
         until switched on.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "kind": { "type": "string", "enum": ["first_30_days", "monthly_results", "risk_alert", "gift_6_month", "gift_12_month"] },
            "enabled": { "type": "boolean" }
        },
        "required": ["kind", "enabled"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn set_subscription_retention(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let kind = args
        .get("kind")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolError::Invalid("kind is required".to_string()))?;
    if ![
        "first_30_days",
        "monthly_results",
        "risk_alert",
        "gift_6_month",
        "gift_12_month",
    ]
    .contains(&kind)
    {
        return Err(ToolError::Invalid(format!(
            "unknown keeping-them item: {kind}"
        )));
    }
    let body = json!({
        "enabled": args.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
    });
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/subscriptions/retention/{kind}"),
        body,
    )
    .await
}

fn approve_subscription_reminders_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_approve_subscription_reminders",
        "WRITE. Approve every reminder message and its timing for a recurring catalogue item, so \
         the item may go on sale. Send confirm=true only after reading the preview (the preview \
         is the same copy the customer receives). The approved snapshot is kept on the item.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "product_id": { "type": "string" },
            "confirm": { "type": "boolean" }
        },
        "required": ["product_id", "confirm"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn approve_subscription_reminders(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let pid = id_arg(args, "product_id")?;
    let body = json!({
        "product_id": pid,
        "confirm": args.get("confirm").and_then(|v| v.as_bool()).unwrap_or(false),
        "approved_by": "MCP tool",
    });
    forward(st, ctx, "POST", "v1/subscriptions/reminders/approve", body).await
}

// ── Sponsorship records and rebooking (kanban t_a3ccbad0, Card 16) ────────────────────────────

fn list_sponsorships_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_sponsorships",
        "READ. This workspace's sponsorship records (newest end date first): sponsor, city, \
         placement, start date, end date, status (upcoming / active / ended / rebooked), the \
         rebook link, how many ending reminders are scheduled or sent, and the report.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "status": { "type": "string", "enum": ["upcoming", "active", "ended", "rebooked"] },
            "city": { "type": "string", "description": "Only this city (e.g. Boca Raton)." },
            "q": { "type": "string", "description": "Search sponsor, city or placement." }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn list_sponsorships(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let mut q: Vec<String> = Vec::new();
    for key in ["status", "city", "q"] {
        if let Some(v) = args
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        {
            q.push(format!("{key}={}", super::url_encode(v.trim())));
        }
    }
    let path = if q.is_empty() {
        "v1/sponsorships".to_string()
    } else {
        format!("v1/sponsorships?{}", q.join("&"))
    };
    forward_get(st, ctx, &path).await
}

fn get_sponsorship_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_sponsorship",
        "READ. One sponsorship in full: the record (city, placement, start and end date, \
         status), its ending reminders (30, 14 and 7 days before the end date — scheduled, sent, \
         held with the reason, or cancelled), the rebook link, and what happened to it.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "id": { "type": "string", "description": "The sponsorship id (uuid)." } },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn get_sponsorship(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward_get(st, ctx, &format!("v1/sponsorships/{id}")).await
}

fn sponsorship_report_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_sponsorship_report",
        "READ. The sponsorship report: active, upcoming, ended and rebooked sponsorships, how \
         many sponsors are on the Lapsed Sponsors list, reminders scheduled / sent / held, and \
         how many sponsorships have no end date (those send no email).",
    )
    .schema(json!({ "type": "object", "properties": {}, "additionalProperties": false }))
    .min_role(Role::ReadOnly)
}

async fn sponsorship_report(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/sponsorships/report").await
}

fn create_sponsorship_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_sponsorship",
        "WRITE. Record a sponsorship by hand for one city (an ad-slot calendar) and one \
         placement. Ad-slot bookings record themselves; use this for a sponsorship sold \
         offline. The end date is optional: without one nothing is emailed and a task is \
         created for the owner.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "calendar_id": { "type": "string", "description": "The city's ad-slot calendar id." },
            "resource_id": { "type": "string", "description": "The placement (position) id on that calendar." },
            "sponsor_email": { "type": "string", "description": "The sponsor's email address." },
            "sponsor_name": { "type": "string" },
            "start_date": { "type": "string", "description": "YYYY-MM-DD (optional)." },
            "end_date": { "type": "string", "description": "YYYY-MM-DD (optional)." }
        },
        "required": ["calendar_id", "resource_id", "sponsor_email"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_sponsorship(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let body = json!({
        "calendar_id": id_arg(args, "calendar_id")?,
        "resource_id": id_arg(args, "resource_id")?,
        "sponsor_email": required(args, "sponsor_email")?,
        "sponsor_name": args.get("sponsor_name").and_then(|v| v.as_str()).unwrap_or(""),
        "start_date": args.get("start_date").and_then(|v| v.as_str()),
        "end_date": args.get("end_date").and_then(|v| v.as_str()),
    });
    forward(st, ctx, "POST", "v1/sponsorships", body).await
}

fn set_sponsorship_end_date_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_set_sponsorship_end_date",
        "WRITE. Set or move one sponsorship's end date (YYYY-MM-DD; send an empty string to \
         clear it). The ending reminders move with it. Clearing the date cancels the reminders \
         and asks the owner for a date. A sponsorship never renews or charges.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "The sponsorship id (uuid)." },
            "end_date": { "type": "string", "description": "YYYY-MM-DD, or empty to clear it." }
        },
        "required": ["id", "end_date"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn set_sponsorship_end_date(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    let raw = required(args, "end_date")?;
    let body = if raw.trim().is_empty() {
        json!({ "end_date": null })
    } else {
        json!({ "end_date": raw.trim() })
    };
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/sponsorships/{id}/end-date"),
        body,
    )
    .await
}

// ── Government bid tracker (kanban t_60eb93ed, Card 17) ──────────────────────────────────────

fn list_bids_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_bids",
        "READ. This workspace's government bids, sorted by the NEXT DEADLINE (soonest first; a bid \
         with no deadline sorts last): title, agency, solicitation number, the due date and time \
         with its time zone, the questions deadline, status (Reviewing, Bidding, Submitted, Won, \
         Lost, No bid), the agency contact and how many reminder tasks are open. Also returns the \
         report (bids with no due date, overdue bids) and the reminder days in force.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "status": { "type": "string", "enum": ["reviewing", "bidding", "submitted", "won", "lost", "no_bid"] },
            "q": { "type": "string", "description": "Search title, agency, solicitation number, bidding business or notes." }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn list_bids(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let mut q: Vec<String> = Vec::new();
    for key in ["status", "q"] {
        if let Some(v) = args
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        {
            q.push(format!("{key}={}", super::url_encode(v.trim())));
        }
    }
    let path = if q.is_empty() {
        "v1/bids".to_string()
    } else {
        format!("v1/bids?{}", q.join("&"))
    };
    forward_get(st, ctx, &path).await
}

fn get_bid_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_bid",
        "READ. One government bid in full: every field, the agency contact, and its reminder tasks \
         (which days before the deadline, their due dates, and the ones cleared with the reason).",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "The bid id (uuid)." }
        },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn get_bid(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    forward_get(st, ctx, &format!("v1/bids/{id}")).await
}

/// The bid fields both writers accept, copied from the arguments that are present.
fn bid_fields(args: &Value) -> Value {
    let mut body = serde_json::Map::new();
    for key in [
        "title",
        "agency",
        "solicitation_number",
        "link",
        "bidding_business",
        "due_at",
        "question_deadline",
        "deadline_tz",
        "status",
        "notes",
        "contact_id",
    ] {
        if let Some(v) = args.get(key).and_then(|v| v.as_str()) {
            body.insert(key.to_string(), json!(v));
        }
    }
    Value::Object(body)
}

fn create_bid_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_bid",
        "WRITE. Record one government bid opportunity. The due date carries a TIME AND A TIME ZONE: \
         send a wall clock like 2027-01-15T14:00 with deadline_tz (America/New_York), or a full \
         instant like 2027-01-15T14:00:00-05:00. The owner's reminder tasks (14, 7 and 2 days before \
         the due date and 2 days before the questions deadline by default) are created at once; a \
         date that has already passed is skipped and one task is made due today instead. Nothing is \
         emailed, and a contact connected to the bid is never messaged automatically.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "title": { "type": "string", "description": "What the opportunity is." },
            "agency": { "type": "string" },
            "solicitation_number": { "type": "string" },
            "link": { "type": "string", "description": "http(s) link to the notice." },
            "bidding_business": { "type": "string", "description": "Which business is bidding." },
            "due_at": { "type": "string", "description": "2027-01-15T14:00 (with deadline_tz) or 2027-01-15T14:00:00-05:00." },
            "question_deadline": { "type": "string", "description": "Same format as due_at (optional)." },
            "deadline_tz": { "type": "string", "description": "IANA zone, e.g. America/New_York (default)." },
            "status": { "type": "string", "enum": ["reviewing", "bidding", "submitted", "won", "lost", "no_bid"] },
            "notes": { "type": "string" },
            "contact_id": { "type": "string", "description": "The agency contact (a contact id in this account). Never messaged automatically." }
        },
        "required": ["title"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_bid(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let mut body = bid_fields(args);
    body["title"] = json!(required(args, "title")?);
    forward(st, ctx, "POST", "v1/bids", body).await
}

fn update_bid_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_bid",
        "WRITE. Change a government bid: move the due date or the questions deadline (its reminder \
         tasks move with it), set the status (Submitted, Lost and No bid CLEAR the tasks still open), \
         or edit any other field. Send an empty string to clear a deadline or the contact. Nothing \
         is emailed.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "The bid id (uuid)." },
            "title": { "type": "string" },
            "agency": { "type": "string" },
            "solicitation_number": { "type": "string" },
            "link": { "type": "string" },
            "bidding_business": { "type": "string" },
            "due_at": { "type": "string", "description": "New due date+time; empty string clears it." },
            "question_deadline": { "type": "string", "description": "New questions deadline; empty string clears it." },
            "deadline_tz": { "type": "string" },
            "status": { "type": "string", "enum": ["reviewing", "bidding", "submitted", "won", "lost", "no_bid"] },
            "notes": { "type": "string" },
            "contact_id": { "type": "string", "description": "A contact id in this account; empty string clears it." }
        },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn update_bid(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args, "id")?;
    let body = bid_fields(args);
    forward(st, ctx, "PATCH", &format!("v1/bids/{id}"), body).await
}

fn set_bid_reminder_days_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_set_bid_reminder_days",
        "WRITE. Set how many days before a bid's due date and questions deadline the owner's own \
         reminder tasks fall (defaults 14, 7, 2 and 2). Every open bid's tasks are re-scheduled at \
         once. These are tasks in the owner's task list — nothing is emailed.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "due_days_before": {
                "type": "array",
                "items": { "type": "integer" },
                "description": "Days before the due date, e.g. [14, 7, 2]."
            },
            "question_days_before": {
                "type": "array",
                "items": { "type": "integer" },
                "description": "Days before the questions deadline, e.g. [2]."
            }
        },
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn set_bid_reminder_days(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let mut body = serde_json::Map::new();
    for key in ["due_days_before", "question_days_before"] {
        if let Some(arr) = args.get(key).and_then(|v| v.as_array()) {
            body.insert(key.to_string(), json!(arr));
        }
    }
    forward(st, ctx, "PUT", "v1/bids/settings", Value::Object(body)).await
}

// ── LEAD SCORING (kanban t_30a87823) ──────────────────────────────────────────────────────────
//
// The Lead Scoring screen shipped before the door named anything on it: a customer could read
// their rules and scores on the screen and through the REST surface, and an agent holding a key
// could reach them only through the generic `coreswift_api` tool, which names nothing. These four
// tools are the door for that screen: the rule book, one contact's score, creating a criterion and
// changing one. Nothing here sends or mails — a rule only changes how a contact ranks.

fn list_scoring_rules_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_scoring_rules",
        "READ. This workspace's lead-scoring rules: one row per criterion — the name, the event \
         that earns (or loses) points, the points, the direction and whether the criterion is \
         switched on. Every account starts with a default set, so the list is never empty. A \
         contact's score is the fit points plus the points its events earned, faded over time.",
    )
    .schema(json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn list_scoring_rules(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "scoring/rules").await
}

fn contact_score_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_contact_score",
        "READ. One contact's lead score in full: total (0-100), the category the engine places it \
         in (interested / qualified / hot), the fit half and the engagement half, and when it was \
         last calculated. Read-only — nothing is re-scored by reading it.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "contact_id": { "type": "string", "description": "The contact's id." }
        },
        "required": ["contact_id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn contact_score(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let contact_id = id_arg(args, "contact_id")?;
    forward_get(st, ctx, &format!("scoring/scores/{contact_id}")).await
}

fn create_scoring_rule_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_scoring_rule",
        "WRITE. Add one lead-scoring criterion: a name, the event that earns (or loses) points \
         (for example email_opened, link_clicked, form_submitted, meeting_booked), how many points \
         it is worth, and the direction (add or subtract). The rule is live for every contact from \
         the next scoring pass; no contact is messaged.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "name": { "type": "string", "description": "What the criterion is called on the screen." },
            "event_type": { "type": "string", "description": "The event that earns the points, e.g. email_opened." },
            "points": { "type": "integer", "description": "How many points the event is worth." },
            "direction": { "type": "string", "description": "add (default) or subtract." }
        },
        "required": ["name", "event_type", "points"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_scoring_rule(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    required(args, "name")?;
    required(args, "event_type")?;
    if args.get("points").and_then(|v| v.as_i64()).is_none() {
        return Err(ToolError::Invalid(
            "points is required (an integer)".to_string(),
        ));
    }
    let payload = body(args, &["name", "event_type", "points", "direction"]);
    forward(st, ctx, "POST", "scoring/rules", Value::Object(payload)).await
}

fn update_scoring_rule_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_scoring_rule",
        "WRITE. Change one lead-scoring criterion by rule_id: its name, the event it listens to, \
         how many points it is worth, the direction, or whether it counts at all (is_active). Send \
         only what changes — a field left out keeps its value. Switch a criterion off instead of \
         deleting it and every visit already scored by it keeps its history.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "rule_id": { "type": "string", "description": "The rule's id from coreswift_list_scoring_rules." },
            "name": { "type": "string" },
            "event_type": { "type": "string" },
            "points": { "type": "integer" },
            "direction": { "type": "string", "description": "add or subtract." },
            "is_active": { "type": "boolean", "description": "Whether the criterion counts." }
        },
        "required": ["rule_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn update_scoring_rule(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let rule_id = id_arg(args, "rule_id")?;
    let mut obj = serde_json::Map::new();
    for key in ["name", "event_type", "direction"] {
        if let Some(v) = args.get(key).and_then(|v| v.as_str()) {
            obj.insert(key.to_string(), json!(v));
        }
    }
    if let Some(p) = args.get("points").and_then(|v| v.as_i64()) {
        obj.insert("points".to_string(), json!(p));
    }
    if let Some(a) = args.get("is_active").and_then(|v| v.as_bool()) {
        obj.insert("is_active".to_string(), json!(a));
    }
    if obj.is_empty() {
        return Err(ToolError::Invalid(
            "send at least one field to change".to_string(),
        ));
    }
    forward(
        st,
        ctx,
        "PATCH",
        &format!("scoring/rules/{rule_id}"),
        Value::Object(obj),
    )
    .await
}

// ── THE PLAYBOOK LIBRARY v5 (kanban t_0a9c4d69, Card 18) ─────────────────────────────────────
// The same handlers the console screen calls: browse the shared library (80 playbooks, 9
// categories, 16 packs), save the account's answers once, install a playbook or a pack as DRAFTS,
// confirm a Check-first note (who + when), and turn an installed playbook on or off. Nothing here
// sends: turn-on is the one door that can, and it refuses in words when a gate is unmet.

fn lib_slug_arg(args: &Value, key: &str) -> Result<String, ToolError> {
    let code = required(args, key)?;
    if code.is_empty()
        || !code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(ToolError::Invalid(format!(
            "{key} must be a library code such as 'courier' or 'contract-to-closing'"
        )));
    }
    Ok(code)
}

fn pct_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn into_payload(args: &Value) -> Value {
    match args
        .get("into")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(id) => json!({ "into": id }),
        None => json!({}),
    }
}

fn library_catalog_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_library_catalog",
        "READ. The playbook library as this account sees it: 9 categories with their counts, the \
         playbooks (goal, industry, pipeline, automations, stops, report, Check-first note, plan \
         tier, locked reason, installed/activated state), the packs, and this account's saved \
         answers. Optional filters: category, industry, goal, q. Changes nothing.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "category": { "type": "string", "description": "e.g. 'Home services'." },
            "industry": { "type": "string", "description": "e.g. 'Courier'." },
            "goal": { "type": "string", "description": "e.g. 'Get customers'." },
            "q": { "type": "string", "description": "Words to look for." }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn library_catalog(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let mut path = "v1/playbook-library/catalog".to_string();
    let mut parts: Vec<String> = Vec::new();
    for key in ["category", "industry", "goal", "q"] {
        if let Some(v) = args
            .get(key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            parts.push(format!("{key}={}", pct_encode(v)));
        }
    }
    if !parts.is_empty() {
        path.push('?');
        path.push_str(&parts.join("&"));
    }
    forward_get(st, ctx, &path).await
}

fn library_playbook_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_library_playbook",
        "READ. One playbook from the library: its goal, pipeline stages, automations, stops, report \
         and every message rendered with THIS account's saved answers, plus whether it is installed, \
         activated, locked by plan tier, and the one sentence that would block turning it on.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "playbook_code": { "type": "string", "description": "e.g. 'contract-to-closing' (from coreswift_library_catalog)." }
        },
        "required": ["playbook_code"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn library_playbook(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let code = lib_slug_arg(args, "playbook_code")?;
    forward_get(st, ctx, &format!("v1/playbook-library/playbooks/{code}")).await
}

fn library_pack_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_library_pack",
        "READ. One pack from the library: every playbook it installs (shared definitions, never \
         copies), whether it is already installed, and whether a release gate still hides it.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "pack_code": { "type": "string", "description": "e.g. 'courier'." }
        },
        "required": ["pack_code"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn library_pack(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let code = lib_slug_arg(args, "pack_code")?;
    forward_get(st, ctx, &format!("v1/playbook-library/packs/{code}")).await
}

fn library_answers_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_library_answers",
        "READ. This account's four saved answers (business name, main service, booking link, who \
         messages come from) and the industry it chose — the values every installed message reuses.",
    )
    .schema(json!({ "type": "object", "properties": {}, "additionalProperties": false }))
    .min_role(Role::ReadOnly)
}

async fn library_answers(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/playbook-library/answers").await
}

fn library_updates_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_library_updates",
        "READ. Installed playbooks whose shared definition changed since this account installed it: \
         what would change, message by message. Nothing is applied until coreswift_library_accept_update.",
    )
    .schema(json!({ "type": "object", "properties": {}, "additionalProperties": false }))
    .min_role(Role::ReadOnly)
}

async fn library_updates(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/playbook-library/updates").await
}

fn library_report_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_library_report",
        "READ. This account's own results for each installed playbook (running, finished, stopped). \
         The results report is on Professional and up.",
    )
    .schema(json!({ "type": "object", "properties": {}, "additionalProperties": false }))
    .min_role(Role::ReadOnly)
}

async fn library_report(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/playbook-library/report").await
}

fn library_accounts_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_library_accounts",
        "READ (platform admin). The accounts an admin can install a playbook into with `into` — \
         the 'Install into' picker.",
    )
    .schema(json!({ "type": "object", "properties": {}, "additionalProperties": false }))
    .min_role(Role::ReadOnly)
}

async fn library_accounts(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/playbook-library/accounts").await
}

fn library_save_answers_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_library_save_answers",
        "WRITE. Save this account's four answers once (business name, main service, booking link, who \
         messages come from) and optionally its industry. Every playbook installed afterwards fills \
         them into its messages. Nothing is sent.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "business": { "type": "string" },
            "service": { "type": "string" },
            "link": { "type": "string" },
            "sender": { "type": "string" },
            "industry": { "type": "string", "description": "One of the library's industries, e.g. 'Courier', 'Real estate', 'Dental and medical'." }
        },
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn library_save_answers(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let mut obj = serde_json::Map::new();
    for key in ["business", "service", "link", "sender", "industry"] {
        if let Some(v) = args.get(key).and_then(|v| v.as_str()) {
            obj.insert(key.to_string(), json!(v));
        }
    }
    if obj.is_empty() {
        return Err(ToolError::Invalid(
            "send at least one answer to save".to_string(),
        ));
    }
    forward(
        st,
        ctx,
        "PUT",
        "v1/playbook-library/answers",
        Value::Object(obj),
    )
    .await
}

fn library_install_playbook_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_library_install_playbook",
        "WRITE. Install ONE playbook into this account as DRAFTS: its pipeline and stages, one draft \
         campaign (email and text steps filled from the account's saved answers), its team tasks and \
         its draft messages. Installing the same playbook twice adds nothing. Nothing is sent. A \
         platform admin may pass `into` (another account's id) to place it there instead.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "playbook_code": { "type": "string", "description": "From coreswift_library_catalog." },
            "into": { "type": "string", "description": "Platform admin only: the account to install into." }
        },
        "required": ["playbook_code"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn library_install_playbook(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let code = lib_slug_arg(args, "playbook_code")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/playbook-library/playbooks/{code}/install"),
        into_payload(args),
    )
    .await
}

fn library_install_pack_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_library_install_pack",
        "WRITE. Install a whole pack as DRAFTS (Courier 10, Government contracting 7, Home services \
         14, Real estate 10, Law office 8, Dental and medical 8, Pharmacy 6, Restaurant 8 …). A pack \
         already installed adds nothing. Nothing is sent. A platform admin may pass `into`.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "pack_code": { "type": "string", "description": "From coreswift_library_catalog." },
            "into": { "type": "string", "description": "Platform admin only: the account to install into." }
        },
        "required": ["pack_code"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn library_install_pack(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let code = lib_slug_arg(args, "pack_code")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/playbook-library/packs/{code}/install"),
        into_payload(args),
    )
    .await
}

fn library_turn_on_playbook_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_library_turn_on_playbook",
        "WRITE — THIS IS THE ONE DOOR THAT CAN MAKE AN INSTALLED PLAYBOOK SEND. Refused in words \
         when: the answers are missing, the Check-first note is not confirmed (who + when), the plan \
         tier does not include it, a message carries wiring/bank instructions or private \
         health/case details, a referral reward is not allowed in this industry, or the playbook is \
         a government-contracting one (those never send automatically).",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "playbook_code": { "type": "string" }
        },
        "required": ["playbook_code"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn library_turn_on_playbook(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let code = lib_slug_arg(args, "playbook_code")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/playbook-library/playbooks/{code}/turn-on"),
        json!({}),
    )
    .await
}

fn library_turn_off_playbook_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_library_turn_off_playbook",
        "WRITE. Turn an installed playbook back to DRAFT: its campaign stops sending and its \
         installed copy is kept.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "playbook_code": { "type": "string" } },
        "required": ["playbook_code"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn library_turn_off_playbook(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let code = lib_slug_arg(args, "playbook_code")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/playbook-library/playbooks/{code}/turn-off"),
        json!({}),
    )
    .await
}

fn library_confirm_check_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_library_confirm_check",
        "WRITE. Record that a person confirmed this playbook's Check-first note (who checked it and \
         when — sent as `who`). An unconfirmed note blocks turning the playbook on.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "playbook_code": { "type": "string" },
            "who": { "type": "string", "description": "The person who checked it." }
        },
        "required": ["playbook_code", "who"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn library_confirm_check(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let code = lib_slug_arg(args, "playbook_code")?;
    let who = required(args, "who")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/playbook-library/playbooks/{code}/confirm-check"),
        json!({ "who": who }),
    )
    .await
}

fn library_accept_update_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_library_accept_update",
        "WRITE. Accept the newer shared wording for one installed playbook. A message the account \
         EDITED is kept as it is; only unedited messages take the new wording.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "playbook_code": { "type": "string" } },
        "required": ["playbook_code"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn library_accept_update(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let code = lib_slug_arg(args, "playbook_code")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/playbook-library/updates/{code}/accept"),
        json!({}),
    )
    .await
}

fn library_confirm_gate_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_library_confirm_gate",
        "WRITE (platform admin). Record the owner's confirmation of a release gate — \
         `legal_privacy_review` opens the Law office, Dental and medical and Pharmacy packs. Sent \
         with who confirmed it.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "gate": { "type": "string", "description": "e.g. 'legal_privacy_review'." },
            "who": { "type": "string" }
        },
        "required": ["gate", "who"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn library_confirm_gate(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let gate = lib_slug_arg(args, "gate")?;
    let who = required(args, "who")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/playbook-library/gates/{gate}/confirm"),
        json!({ "who": who }),
    )
    .await
}

fn library_set_tier_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_library_set_tier",
        "WRITE (platform admin). Move one playbook to another plan tier without a release: 0 = every \
         plan, 1 = Starter and up, 2 = Professional and up, 3 = Enterprise and Agency.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "playbook_code": { "type": "string" },
            "min_plan_rank": { "type": "integer", "minimum": 0, "maximum": 3 }
        },
        "required": ["playbook_code", "min_plan_rank"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn library_set_tier(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let code = lib_slug_arg(args, "playbook_code")?;
    let rank = args
        .get("min_plan_rank")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| ToolError::Invalid("min_plan_rank is required (0 to 3)".to_string()))?;
    forward(
        st,
        ctx,
        "PUT",
        &format!("v1/playbook-library/playbooks/{code}/tier"),
        json!({ "min_plan_rank": rank }),
    )
    .await
}
