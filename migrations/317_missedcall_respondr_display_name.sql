-- 317_missedcall_respondr_display_name.sql — display name only:
-- "MissedCall Responder" -> "MissedCall Respondr" (David ruling 2026-12-22, kanban t_88db4421).
--
-- The slug/route/DB key stays `missedcall-responder` and the base URL stays
-- app.missedcallrespondr.com; only the operator-facing name changes. The seeded rows from
-- 025_create_native_app_connections.sql and 069_integration_center_hub.sql are not rewritten
-- (migration history is immutable) — this migration updates the live rows in place.
UPDATE available_providers
   SET name = 'MissedCall Respondr'
 WHERE key = 'missedcall-responder'
   AND name <> 'MissedCall Respondr';

UPDATE native_apps
   SET name = 'MissedCall Respondr'
 WHERE slug = 'missedcall-responder'
   AND name <> 'MissedCall Respondr';
