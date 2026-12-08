-- 268_ai_provider_owner_workspace_flag.sql — the OWNER'S OWN workspace is an owner workspace.
--
-- Why this exists (kanban t_252d5e94). Migration 267 put the owner-only rule in the DATABASE:
-- `tenants.ai_provider` may hold 'claude_subscription' only when `is_portfolio` is true. That is
-- the strongest of the three layers (handler refusal, DB rule, the bridge's own allowlist) and it
-- stays exactly as 267 wrote it. What was wrong was the DATA it reads: the owner's own
-- SwiftSoftware workspace carried `is_portfolio = false`, even though every other guard in this
-- app already treats it as the owner's (`tenant_purge::PROTECTED_MARKERS` names "swiftsoftware",
-- and the Claude bridge's allowlist — /opt/swift/secure/ai-bridge.env, AI_BRIDGE_WORKSPACES —
-- includes this workspace's id). Measured live 2026-12-08: choosing the subscription there
-- answered 500 on `ai_provider_subscription_owner_only` while the same choice worked on the five
-- portfolio companies.
--
-- So: the flag was incomplete, not the rule. This is a one-row data correction, idempotent, and it
-- only ever turns the flag ON for the workspace whose slug is the owner's own company. Nothing is
-- deleted; no customer workspace is touched (a customer's slug is not 'swiftsoftware').
UPDATE tenants
   SET is_portfolio = true,
       updated_at   = now()
 WHERE slug = 'swiftsoftware'
   AND COALESCE(is_portfolio, false) = false;

-- Debris from an earlier draft of 267 that never reached the committed migration: a trigger
-- function that guarded a table (`ai_workspace_settings`) this app does not have. Nothing depends
-- on it (checked: no pg_trigger uses it), and a dead guard reads as protection that is not there.
DROP FUNCTION IF EXISTS ai_workspace_settings_owner_only();
