-- 0348: retired agents (prd-retire-agent-v1 S1, 0.47.7).
--
-- `agent_retirements`: one row per retired workspace. A row means "retired":
-- nothing wakes the agent, no session starts, and anyone who messages it gets
-- `agent_retired` with the date, the note and the successor. Unretire deletes
-- the row (the audit log keeps the history). `door` is how the person came
-- in: 'login', 'owner-token' or 'admin-agent'. `was_admin_agent`: it was a K5
-- Admin Agent when retired; retire turns that off, and bringing it back says
-- so (turning it on again is the owner's).
--
-- `agent_retirement_peers`: the paired peers that could reach the agent at
-- retire time (the roster rule, taken before its switches went off). Only
-- these get the federated `agent_retired` answer; every other peer gets the
-- same answer as an unknown name. Unretire drops them with the row.
--
-- `agent_retired_refusals`: one counted row per (agent, sender, path), so a
-- caller that loops costs one row. No message content is ever stored.
--
-- The store is `crate::agent_retirement`. Safe to run again (IF NOT EXISTS).
CREATE TABLE IF NOT EXISTS agent_retirements (
    project_id TEXT PRIMARY KEY NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    retired_at INTEGER NOT NULL,
    retired_by TEXT NOT NULL,
    door       TEXT NOT NULL DEFAULT '',
    note       TEXT NOT NULL DEFAULT '',
    successor  TEXT NOT NULL DEFAULT '',
    was_admin_agent INTEGER NOT NULL DEFAULT 0
);
--> statement-breakpoint
CREATE TABLE IF NOT EXISTS agent_retirement_peers (
    project_id TEXT NOT NULL REFERENCES agent_retirements(project_id) ON DELETE CASCADE,
    peer_id    TEXT NOT NULL,
    PRIMARY KEY (project_id, peer_id)
);
--> statement-breakpoint
CREATE TABLE IF NOT EXISTS agent_retired_refusals (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    sender     TEXT NOT NULL,
    path       TEXT NOT NULL,
    count      INTEGER NOT NULL DEFAULT 0,
    first_at   INTEGER NOT NULL,
    last_at    INTEGER NOT NULL,
    PRIMARY KEY (project_id, sender, path)
);
