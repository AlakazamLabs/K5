-- 0364: the roles of a database, and the record of every privileged step.
-- Store: `k2-sql` `db_roles::record`.
--
-- * `db_roles`: one row per Postgres role an agent made (or, later,
--   claimed) for one database. `name` is the agent's short name, `pg_role`
--   the real one. What it may do is here too, and is set again from here
--   after anything that resets it. Never a password: a login's URL is in
--   the workspace's vault under `vault_name`, and the engine vault keeps the
--   SCRAM verifier under `verifier_ref`.
-- * `db_role_members`: memberships an agent gave, by real names.
-- * `db_app_timeouts`: time limits an agent set on an App's login, kept
--   here because the login's name changes when it is made anew.
-- * `db_platform_roles`: K2's own roles of a database as `k2.platform_roles()`
--   last answered, so a change of that list writes one line.
-- * `db_admin_steps`: one row per step, written before the step runs and
--   updated with its outcome. `running` after a crash is settled at the
--   next start. Never file text, a password or a verifier.
CREATE TABLE IF NOT EXISTS db_roles (
    id TEXT PRIMARY KEY NOT NULL,
    database_id TEXT NOT NULL,
    name TEXT NOT NULL,
    pg_role TEXT NOT NULL,
    origin TEXT NOT NULL DEFAULT 'made' CHECK (origin IN ('made', 'claimed')),
    exact_name INTEGER NOT NULL DEFAULT 0,
    is_owner INTEGER NOT NULL DEFAULT 0,
    can_login INTEGER NOT NULL DEFAULT 0,
    bypass_rls INTEGER NOT NULL DEFAULT 0,
    set_principal INTEGER NOT NULL DEFAULT 0,
    connection_limit INTEGER,
    -- JSON object: statement, lock, idle-transaction, idle, transaction
    timeouts TEXT NOT NULL DEFAULT '{}',
    vault_name TEXT,
    verifier_ref TEXT,
    -- 'making': its CREATE ROLE has not answered yet
    state TEXT NOT NULL DEFAULT 'making' CHECK (state IN ('making', 'ready', 'dropped')),
    created_by TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
--> statement-breakpoint
CREATE UNIQUE INDEX IF NOT EXISTS idx_db_roles_name ON db_roles (database_id, name) WHERE state <> 'dropped';
--> statement-breakpoint
CREATE UNIQUE INDEX IF NOT EXISTS idx_db_roles_owner ON db_roles (database_id) WHERE is_owner = 1 AND state <> 'dropped';
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS idx_db_roles_pg_role ON db_roles (pg_role);
--> statement-breakpoint
CREATE TABLE IF NOT EXISTS db_role_members (
    database_id TEXT NOT NULL,
    role TEXT NOT NULL,
    member TEXT NOT NULL,
    -- what the agent called it: a short name, 'agent' or 'app:<app>'
    member_label TEXT NOT NULL,
    inherit INTEGER NOT NULL DEFAULT 1,
    can_set INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (database_id, role, member)
);
--> statement-breakpoint
CREATE TABLE IF NOT EXISTS db_app_timeouts (
    database_id TEXT NOT NULL,
    app_id TEXT NOT NULL,
    timeouts TEXT NOT NULL DEFAULT '{}',
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (database_id, app_id)
);
--> statement-breakpoint
CREATE TABLE IF NOT EXISTS db_platform_roles (
    database_id TEXT NOT NULL,
    role TEXT NOT NULL,
    kind TEXT NOT NULL,
    PRIMARY KEY (database_id, role)
);
--> statement-breakpoint
CREATE TABLE IF NOT EXISTS db_admin_steps (
    id TEXT PRIMARY KEY NOT NULL,
    seq INTEGER NOT NULL,
    at INTEGER NOT NULL,
    finished_at INTEGER,
    database_id TEXT NOT NULL,
    database_name TEXT NOT NULL,
    project_id TEXT NOT NULL,
    -- 'agent:<address>', 'person' or 'system'
    actor TEXT NOT NULL,
    operation TEXT NOT NULL,
    role TEXT,
    -- the choices made, as JSON (names and options only)
    detail TEXT NOT NULL DEFAULT '{}',
    file_name TEXT,
    file_sha256 TEXT,
    file_bytes INTEGER,
    dry_run INTEGER NOT NULL DEFAULT 0,
    outcome TEXT NOT NULL DEFAULT 'running' CHECK (outcome IN ('running', 'done', 'failed', 'refused')),
    -- 1: K2 stopped before it heard how the step ended, and found out later
    settled INTEGER NOT NULL DEFAULT 0,
    sqlstate TEXT,
    approved_by TEXT,
    before_hash TEXT,
    after_hash TEXT,
    change_count INTEGER,
    -- the first 50 changes, a JSON array
    changes TEXT
);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS idx_db_admin_steps_db ON db_admin_steps (database_id, seq);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS idx_db_admin_steps_running ON db_admin_steps (outcome) WHERE outcome = 'running';
