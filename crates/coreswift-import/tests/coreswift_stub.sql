-- Stand-in for CoreSwift's own tables, used only by the tests and the demo.
-- Do NOT run this on the real database.
--
-- These are the shapes `src/schema.rs` reads on the LIVE CoreSwift database (David, 2026-12-30):
-- contact tags in `tag_assignments`, contact custom fields in `contact_custom_fields` +
-- `contact_field_values`, notes as a text column on the contact, consent as `email_suppressions`
-- rows and `contacts.sms_opt_in`, and the activity tables Undo checks before deleting anyone.
CREATE TABLE tenants (id uuid PRIMARY KEY DEFAULT gen_random_uuid());
CREATE TABLE contacts (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid NOT NULL,
    first_name text, last_name text, email text, phone text, company text, job_title text,
    address_line1 text, city text, state text, postal_code text, country text, source text,
    notes text,
    sms_opt_in boolean, sms_opt_in_at timestamptz, sms_opt_in_source text,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE UNIQUE INDEX contacts_email ON contacts (tenant_id, lower(email));

CREATE TABLE tags (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid NOT NULL, name text NOT NULL);
CREATE TABLE tag_assignments (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tag_id uuid NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    entity_type text NOT NULL, entity_id uuid NOT NULL, tenant_id uuid,
    assigned_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX tag_assignments_entity ON tag_assignments (entity_type, entity_id, tag_id);

CREATE TABLE contact_custom_fields (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid NOT NULL,
    key text NOT NULL, label text NOT NULL, field_type text NOT NULL DEFAULT 'text',
    options jsonb NOT NULL DEFAULT '[]', position int NOT NULL DEFAULT 0,
    source_app text NOT NULL DEFAULT 'external', is_active boolean NOT NULL DEFAULT true,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, key));
CREATE TABLE contact_field_values (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    contact_id uuid NOT NULL REFERENCES contacts(id) ON DELETE CASCADE,
    field_id uuid NOT NULL REFERENCES contact_custom_fields(id) ON DELETE CASCADE,
    value text, tenant_id uuid NOT NULL, created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE email_suppressions (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid NOT NULL, address text NOT NULL,
    mail_class text NOT NULL DEFAULT 'all', reason text NOT NULL CHECK (reason IN ('unsubscribed','hard_bounce','complaint','manual','provider')), source text,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());

-- Activity tables: Undo must never delete a contact that has history in one of these.
CREATE TABLE contact_message_log (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE booking_orders (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE opportunities (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE tasks (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE call_results (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE tickets (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);

-- ACTIVITY CENSUS EXTRA: the rest of the tables schema::used_since checks before Undo deletes
-- a contact. One column of each shape the live database has (2026-12-31).
CREATE TABLE affiliate_commissions (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE agency_clients (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE automation_entries (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE automation_stops (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE bids (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE checkout_offer_decisions (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE contact_attribution (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE contact_enrichment (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE contact_next_steps (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE contact_welcomes (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE coupon_redemptions (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE delivery_access (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE email_campaign_branch_log (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE email_campaign_enrollments (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, entity_type text, entity_id uuid);
CREATE TABLE esign_documents (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE events (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE fit_scores (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE invoices (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE link_clicks (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE link_tokens (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE list_members (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE message_cap_held (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE outbound_messages (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE outreach_drafts (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE portal_files (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE prequal_submissions (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE product_views (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE purchases (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE quotes (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE referral_links (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE round_robin_assignments (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE sale_attributions (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE score_history (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE scores (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE sequence_events (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE slot_bookings (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE sponsorships (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE subscriptions (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE win_back_entries (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE account_health (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, entity_type text, entity_id uuid);
CREATE TABLE app_sync_logs (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, entity_type text, entity_id uuid);
CREATE TABLE audit_logs (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, entity_type text, entity_id uuid);
CREATE TABLE checklist_instances (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, entity_type text, entity_id uuid);
CREATE TABLE credit_transactions (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, entity_type text, entity_id uuid);
CREATE TABLE delayed_actions (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, entity_type text, entity_id uuid);
CREATE TABLE health_thresholds (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, entity_type text, entity_id uuid);
CREATE TABLE prepopulated_data (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, entity_type text, entity_id uuid);
CREATE TABLE canvas_enrollments (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id text, contact_id text);
CREATE TABLE email_message_log (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, address text);
CREATE TABLE email_events (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, address text);
CREATE TABLE integration_mapping_runs (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
