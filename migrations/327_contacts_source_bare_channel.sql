-- kanban t_6c5be527 — `contacts.source` stores the CHANNEL label, not the tag spelling.
--
-- Migration 269 wrote the tag spelling (`Source: Inbound Email`) into the column. The Integration
-- Center's lead-sources rollup reads this column for every row that carries no
-- `metadata.source_app`, so each channel lead painted an "Unrecognized source — add it to the hub
-- contract if it is a real capture app" row in the console (SwiftImpact: 5 inbound-email
-- contacts, plus the same shape in every other workspace).
--
-- The writers (`contacts::source::record` / `record_bulk`, `external_api`) now store the bare
-- label (`Inbound Email`); the `Source: <Label>` TAG is unchanged and is where the prefix belongs.
-- This strips the prefix from the rows already stored. Idempotent: a bare label matches nothing.
UPDATE contacts
   SET source = btrim(regexp_replace(source, '^source:[[:space:]]*', '', 'i'))
 WHERE source ~* '^source:[[:space:]]*'
   AND btrim(regexp_replace(source, '^source:[[:space:]]*', '', 'i')) <> '';
