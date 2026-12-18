-- 0365: each person's own desktop sounds (0.47.7). Until now the sound an
-- agent makes was one switch per workspace for everyone
-- (`projects.completion_sound_enabled`, 0101) under one server switch. Those
-- stay, as what a person hears until they choose for themselves; nothing here
-- is filled in, so no one's sound changes on update.
-- principal is a person key, as in 0157: 'owner' | a connect username.
CREATE TABLE IF NOT EXISTS notify_sound_prefs (
    principal  TEXT NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    sound      INTEGER NOT NULL CHECK (sound IN (0, 1)),
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (principal, project_id)
);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS idx_notify_sound_prefs_project ON notify_sound_prefs(project_id);
--> statement-breakpoint
-- One row per person who chose something for the whole server. NULL: not
-- chosen. sound_when: done | needs_you | both. tone: one of COMPLETION_SOUNDS.
CREATE TABLE IF NOT EXISTS notify_sound_server_prefs (
    principal  TEXT PRIMARY KEY NOT NULL,
    sound_all  INTEGER CHECK (sound_all IN (0, 1)),
    sound_when TEXT,
    tone       TEXT,
    volume     INTEGER CHECK (volume BETWEEN 0 AND 100),
    updated_at INTEGER NOT NULL
);
