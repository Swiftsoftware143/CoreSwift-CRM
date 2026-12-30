-- Stand-in for CoreSwift's own tables, used only by the tests and the demo.
-- Do NOT run this on the real database.
CREATE TABLE contacts (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid NOT NULL,
    first_name text, last_name text, email text, phone text, company text, job_title text,
    address text, city text, state text, postal_code text, country text, website text, source text,
    email_status text NOT NULL DEFAULT 'unknown', sms_status text NOT NULL DEFAULT 'unknown',
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE UNIQUE INDEX contacts_email ON contacts (tenant_id, lower(email));
CREATE TABLE tags (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid NOT NULL, name text NOT NULL);
CREATE TABLE contact_tags (contact_id uuid REFERENCES contacts(id) ON DELETE CASCADE,
    tag_id uuid REFERENCES tags(id) ON DELETE CASCADE, PRIMARY KEY (contact_id, tag_id));
CREATE TABLE custom_fields (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid NOT NULL,
    key text NOT NULL, label text NOT NULL, field_type text NOT NULL, options jsonb NOT NULL DEFAULT '[]',
    UNIQUE (tenant_id, key));
CREATE TABLE contact_custom_values (contact_id uuid REFERENCES contacts(id) ON DELETE CASCADE,
    field_id uuid REFERENCES custom_fields(id) ON DELETE CASCADE, value text NOT NULL, PRIMARY KEY (contact_id, field_id));
CREATE TABLE contact_notes (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), tenant_id uuid NOT NULL,
    contact_id uuid REFERENCES contacts(id) ON DELETE CASCADE, body text NOT NULL, created_at timestamptz NOT NULL DEFAULT now());
