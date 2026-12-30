-- Stand-in for CoreSwift's own tables, used only by the tests and the demo.
-- Do NOT run this on the real database.
--
-- These are the shapes `src/schema.rs` reads on the LIVE CoreSwift database (David, 2026-12-30):
-- contact tags in `tag_assignments`, contact custom fields in `contact_custom_fields` +
-- `contact_field_values`, notes as a text column on the contact, consent as `email_suppressions`
-- rows and `contacts.sms_opt_in`, and the activity tables Undo checks before deleting anyone.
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
    mail_class text NOT NULL DEFAULT 'all', reason text, source text,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());

-- Activity tables: Undo must never delete a contact that has history in one of these.
CREATE TABLE contact_message_log (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE booking_orders (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE opportunities (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE tasks (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE call_results (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
CREATE TABLE tickets (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid, contact_id uuid);
