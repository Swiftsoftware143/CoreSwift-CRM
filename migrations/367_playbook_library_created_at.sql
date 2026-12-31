-- 367_playbook_library_created_at.sql — the playbook library's two audit-floor columns
-- (kanban t_0a9c4d69, Card 18).
--
-- The arch gate's H2 check ("a tenant table without created_at") caught two of this card's tables:
-- `library_answers` carried only updated_at and `library_check_confirmations` only confirmed_at.
-- Both get a created_at (the audit floor every tenant table carries). Additive, guarded, no
-- backfill needed (the rows are new; DEFAULT now() stamps them).

ALTER TABLE public.library_answers
    ADD COLUMN IF NOT EXISTS created_at timestamptz NOT NULL DEFAULT now();

ALTER TABLE public.library_check_confirmations
    ADD COLUMN IF NOT EXISTS created_at timestamptz NOT NULL DEFAULT now();

COMMENT ON COLUMN public.library_answers.created_at IS
    'When this account first saved its library answers (kanban t_0a9c4d69).';
COMMENT ON COLUMN public.library_check_confirmations.created_at IS
    'When this Check-first confirmation row was written (kanban t_0a9c4d69).';
