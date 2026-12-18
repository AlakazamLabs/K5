-- A copy of 0360_model_profiles.sql (custom models), for
-- migration_0359_tests' upgrade with 0360 beside 0359. Test data only.
-- 0360: custom models (0.47.7). A model profile is a small JSON file that
-- says how K2 starts, talks to and listens to a custom model
-- (`k2_core::models::profile`). Additive only: no existing row changes, and
-- an agent preset with no profile keeps working from its own columns.
--
-- One row per revision. A draft may change; once it was submitted its file
-- is fixed (the trigger), so what a person approved is what runs, and a
-- session keeps the revision it started with.
CREATE TABLE IF NOT EXISTS model_profiles (
    id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    -- draft | waiting | approved | retired
    state TEXT NOT NULL DEFAULT 'draft' CHECK (state IN ('draft', 'waiting', 'approved', 'retired')),
    -- The exact file.
    profile_json TEXT NOT NULL,
    -- sha256 over what runs (`Checked::runs_hash`).
    runs_hash TEXT NOT NULL,
    -- Where it came from: shipped | file | person | agent.
    origin TEXT NOT NULL,
    -- Who wrote it (`owner`, `login:<user>`, `agent:<workspace id>`).
    created_by TEXT NOT NULL,
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    -- The workspace whose agent drafted it; NULL for a person's.
    workspace_id TEXT,
    approved_by TEXT,
    approved_at INTEGER,
    -- What its last test proved (JSON), and when.
    tested TEXT,
    tested_at INTEGER,
    PRIMARY KEY (id, revision)
);
--> statement-breakpoint
CREATE TRIGGER IF NOT EXISTS model_profiles_fixed
BEFORE UPDATE OF id, revision, profile_json, runs_hash ON model_profiles
WHEN OLD.state <> 'draft'
BEGIN
    SELECT RAISE(ABORT, 'a submitted model profile never changes; make a new revision');
END;

--> statement-breakpoint
-- The profile a preset runs by. NULL: the preset's own columns are all there is.
ALTER TABLE agent_presets ADD COLUMN profile_id TEXT;
--> statement-breakpoint
ALTER TABLE agent_presets ADD COLUMN profile_revision INTEGER;

--> statement-breakpoint
-- What an extra tab was started from, so its Thread, its address, its wake
-- and its restart know the model and not only a program's file name. NULL for
-- a shell, a one-off command and a built-in started by name.
ALTER TABLE workspace_tab_sessions ADD COLUMN preset_id TEXT;
--> statement-breakpoint
ALTER TABLE workspace_tab_sessions ADD COLUMN profile_revision INTEGER;
--> statement-breakpoint
-- 1: a custom model that takes messages (a Thread, an address).
ALTER TABLE workspace_tab_sessions ADD COLUMN custom_agent INTEGER NOT NULL DEFAULT 0;
