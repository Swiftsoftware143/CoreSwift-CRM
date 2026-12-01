-- 245_dav_carddav.sql
-- CardDAV sync (kanban t_c335f8fa): Apple Contacts, Thunderbird and Outlook can sync this
-- workspace's contacts. Two things are needed and neither existed:
--
--   1. a credential a DAV client can send. DAV clients speak HTTP Basic and cannot attach a
--      bearer token, so a signed-in person mints an APP PASSWORD in Profile -> App passwords.
--      Only the argon2 hash is stored (the same hasher `auth::handlers::hash_password` uses, so
--      one scheme, one answer to "does this password match"), the plaintext is shown once.
--
--   2. a stable identity per contact. A vCard's UID is what a client keys its local copy on, and
--      an ETag is what makes "did this change since I read it" answerable. `contacts` had
--      neither, so the same row would arrive as a new card on every sync.
--
-- ONE WRITER RULE, enforced by the DATABASE and not by five handlers: `gen_random_uuid()` is the
-- column DEFAULT and a BEFORE INSERT OR UPDATE trigger stamps both columns. Every contact writer
-- in the tree (the console/API create, CSV import, the cross-app api-key upsert, the data-mapping
-- runner, the webhook `contacts.create`, deals, bookings, inbound mail, tag sync) inserts
-- without naming these columns and therefore gets them; a writer added next month does too. That
-- is the only shape that cannot be half-applied.
--
-- The ETag is deliberately NOT derived from `updated_at`: several writers update a row without
-- touching that column, and two writes inside the same statement would share a timestamp. It is
-- a fresh random token on every write, which is exactly what a strong ETag must be.

CREATE TABLE IF NOT EXISTS dav_app_passwords (
    id uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    tenant_id uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    label varchar(100) NOT NULL,
    -- argon2 PHC string, the same scheme as `users.password_hash`. Never returned by a route.
    password_hash text NOT NULL,
    last_used_at timestamptz,
    revoked_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now()
);
-- The lookup every DAV request makes: this user's live app passwords.
CREATE INDEX IF NOT EXISTS idx_dav_app_passwords_user
    ON dav_app_passwords (user_id) WHERE revoked_at IS NULL;
CREATE INDEX IF NOT EXISTS idx_dav_app_passwords_tenant ON dav_app_passwords (tenant_id);

-- ── the contact identity a vCard needs ────────────────────────────────────────────────────────
ALTER TABLE contacts ADD COLUMN IF NOT EXISTS ical_uid uuid;
UPDATE contacts SET ical_uid = gen_random_uuid() WHERE ical_uid IS NULL;
ALTER TABLE contacts ALTER COLUMN ical_uid SET DEFAULT gen_random_uuid();
ALTER TABLE contacts ALTER COLUMN ical_uid SET NOT NULL;
-- Unique INSIDE a workspace (two workspaces may legitimately sync the same vCard), which is also
-- the index the item lookup uses.
CREATE UNIQUE INDEX IF NOT EXISTS uq_contacts_tenant_ical_uid ON contacts (tenant_id, ical_uid);

ALTER TABLE contacts ADD COLUMN IF NOT EXISTS etag text;
UPDATE contacts SET etag = md5(random()::text || clock_timestamp()::text || id::text)
 WHERE etag IS NULL;
ALTER TABLE contacts ALTER COLUMN etag
    SET DEFAULT (md5(random()::text || clock_timestamp()::text));

CREATE OR REPLACE FUNCTION coreswift_contacts_dav_stamp() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.ical_uid IS NULL THEN
        NEW.ical_uid := gen_random_uuid();
    END IF;
    IF TG_OP = 'UPDATE' THEN
        -- A new token on every real change. A writer that re-saves the identical row still gets a
        -- new ETag; that is safe (a client re-reads one card), while a STALE ETag would make a
        -- sync miss an edit, which is not.
        IF NEW.etag IS NOT DISTINCT FROM OLD.etag THEN
            NEW.etag := md5(random()::text || clock_timestamp()::text || NEW.id::text);
        END IF;
    ELSE
        NEW.etag := COALESCE(NEW.etag, md5(random()::text || clock_timestamp()::text || NEW.id::text));
    END IF;
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS trg_contacts_dav_stamp ON contacts;
CREATE TRIGGER trg_contacts_dav_stamp
    BEFORE INSERT OR UPDATE ON contacts
    FOR EACH ROW EXECUTE FUNCTION coreswift_contacts_dav_stamp();
