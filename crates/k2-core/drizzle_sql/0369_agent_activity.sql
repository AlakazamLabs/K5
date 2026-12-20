-- 0369: what each agent changed (0.47.7, `k5 activity --agent`). One row
-- per successful change made with a session's passport: when, which agent,
-- from which session, the verb, the target's name, whose rights it used and
-- how the agent was known. Names only: never a message's text, a secret, a
-- setting's value or a file's contents. Rows are kept 90 days, and at most a
-- fixed number per workspace (`k2_core::agent_activity`). Additive only:
-- starts empty, nothing older is written into it. Numbers 0361 to 0368 are
-- other branches' and need not have run.
CREATE TABLE IF NOT EXISTS agent_activity (
  id           INTEGER PRIMARY KEY,
  at           INTEGER NOT NULL,
  workspace_id TEXT NOT NULL,
  session_id   TEXT NOT NULL DEFAULT '',
  session_kind TEXT NOT NULL DEFAULT '',
  session_name TEXT NOT NULL DEFAULT '',
  what         TEXT NOT NULL,
  target       TEXT NOT NULL DEFAULT '',
  acted_for    TEXT NOT NULL DEFAULT '',
  ref          TEXT NOT NULL DEFAULT '',
  rights       TEXT NOT NULL DEFAULT 'own',
  proof        TEXT NOT NULL DEFAULT 'passport',
  server       TEXT NOT NULL DEFAULT '',
  -- An on/off setting's new value ('true' | 'false'), when the change set one
  -- switch; else ''. Never any other value.
  value        TEXT NOT NULL DEFAULT ''
);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS agent_activity_by_agent ON agent_activity (workspace_id, at);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS agent_activity_by_time ON agent_activity (at);
--> statement-breakpoint
-- What a change made (a message, a job, a card), for the list's pages.
CREATE INDEX IF NOT EXISTS agent_activity_by_ref ON agent_activity (ref) WHERE ref != '';
--> statement-breakpoint
-- When this server began keeping the list: the first time this ran, in Unix
-- milliseconds. One row; never written again.
CREATE TABLE IF NOT EXISTS agent_activity_started (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  at INTEGER NOT NULL
);
--> statement-breakpoint
INSERT OR IGNORE INTO agent_activity_started (id, at) VALUES (1, CAST(strftime('%s', 'now') AS INTEGER) * 1000);
