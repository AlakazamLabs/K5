-- 0371: the Supabase-compatible layer, switched off without losing its
-- settings (app_compat, 0326).
--
-- app_compat_kept: `k2 app compat off` moves the App's app_compat row and
-- its trusted issuers here, out of the two live tables. Every reader of
-- those (the doors, the issuer check, the users' sync, an older daemon
-- after a downgrade) sees the layer off; nothing has to look at a flag.
-- `on` moves them back, but what lets more callers reach the App's data on
-- its public host (anon, the public server key, unknown emails, origins,
-- issuers) only for a person: turned on by an agent, or on another
-- database, the row stays beside the live one and holds just those, still
-- out of force. `off --forget` and uninstalling the App delete it. The
-- columns up to updated_at are app_compat's own, in its order (a test
-- holds the two equal); `issuers` is the JSON array of the App's
-- app_identity_issuers rows.
--
-- app_compat_unlisted: per database, how many people auth.users holds who
-- are no user of its Apps and whom K2 didn't remove (it leaves them), as
-- the last sync saw it, and whom of them the owner has been told of (the
-- start of each id's SHA-256, a JSON array), so they hear of each person
-- once. No ids, no addresses.
CREATE TABLE IF NOT EXISTS app_compat_kept (
    app_id                   TEXT PRIMARY KEY NOT NULL,
    database_id              TEXT NOT NULL,
    database_name            TEXT NOT NULL,
    authenticator_role       TEXT NOT NULL,
    authenticator_secret_ref TEXT NOT NULL,
    claims_key_ref           TEXT NOT NULL,
    anon                     INTEGER NOT NULL DEFAULT 0,
    service_key_public       INTEGER NOT NULL DEFAULT 0,
    origins                  TEXT NOT NULL DEFAULT '[]',
    schemas                  TEXT NOT NULL DEFAULT '["public"]',
    limits                   TEXT NOT NULL DEFAULT '{}',
    sub_mode                 TEXT NOT NULL DEFAULT 'token' CHECK (sub_mode IN ('token', 'user')),
    unknown_email            TEXT NOT NULL DEFAULT 'refuse' CHECK (unknown_email IN ('refuse', 'authenticated')),
    users_synced_at          INTEGER,
    created_by               TEXT NOT NULL,
    created_at               INTEGER NOT NULL,
    updated_at               INTEGER NOT NULL,
    issuers                  TEXT NOT NULL DEFAULT '[]',
    kept_at                  INTEGER NOT NULL,
    kept_by                  TEXT NOT NULL
);
--> statement-breakpoint
CREATE TABLE IF NOT EXISTS app_compat_unlisted (
    database_name TEXT PRIMARY KEY NOT NULL,
    people        INTEGER NOT NULL,
    seen          TEXT NOT NULL DEFAULT '[]',
    seen_at       INTEGER NOT NULL
);
