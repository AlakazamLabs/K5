-- 0359: one owner per delivery row. Store: `crate::hire::deliveries`;
-- the table of moves: `crate::hire::deliveries::rule`.
--
-- `msg_deliveries` is rebuilt (0355's state CHECK is a column constraint,
-- so a new state needs a new table), every row and column kept, so that:
--   * owner: who may write the row's state now: `typed` (the typed path,
--     the message hold, Postal) or `pane` (the agent pane's settle
--     function, for the delivery's newest command). NULL means typed (a row
--     written before 0359, or by an older release after a downgrade).
--   * state also takes failed_unsent (a pane command that failed before it
--     was ever sent: nothing was typed, so the same delivery may be tried
--     again) and landed (a Postal message its plan put in the inbox or on a
--     Thread, not in the agent's terminal; never `delivered`).
--
-- Kept exactly: the four indexes (msg_deliveries_target,
-- msg_deliveries_sender, and the partial UNIQUE msg_deliveries_postal_msg_id
-- and msg_deliveries_badge), each column's type, default and CHECK. No
-- foreign key points at this table, so the rebuild cascades into nothing.
--
-- The row count is checked inside the migration's transaction, before the
-- old table is dropped: a mismatch fails the CHECK of a temporary table,
-- and the whole migration rolls back. A failure of this migration doesn't
-- stop the daemon's boot (`db::soft_migration`): the migrations after it
-- still apply, and it is retried every minute. No later migration may name
-- msg_deliveries or pane_commands (a test fails the build; at run time one
-- is skipped until this applies).
DROP TABLE IF EXISTS msg_deliveries_0359;
--> statement-breakpoint
CREATE TABLE msg_deliveries_0359 (
    id TEXT PRIMARY KEY,
    sender_workspace_id TEXT,
    sender_label TEXT,
    via TEXT NOT NULL CHECK (via IN ('passport', 'owner', 'api-key', 'postal', 'federation')),
    actor TEXT,
    on_behalf_of TEXT,
    target_workspace_id TEXT,
    target TEXT NOT NULL,
    delivered INTEGER NOT NULL DEFAULT 0,
    at INTEGER NOT NULL DEFAULT (unixepoch()),
    body_sha256 TEXT CHECK (body_sha256 IS NULL OR length(body_sha256) = 64),
    badge TEXT CHECK (badge IS NULL OR length(badge) = 22),
    postal_msg_id TEXT,
    sender_address TEXT,
    sender_fingerprint TEXT,
    landed TEXT,
    summary TEXT,
    chatter_doc_id TEXT,
    state TEXT CHECK (state IS NULL OR state IN ('pending', 'typed_in', 'typed_in_busy', 'failed', 'failed_unsent', 'sent_remote', 'queued_remote', 'declined_remote', 'held_in_pane', 'waiting_in_turn', 'accepted', 'refused', 'held_at_prompt', 'landed')),
    attempts INTEGER,
    woke INTEGER,
    wake_ms INTEGER,
    target_session_id TEXT,
    reason TEXT,
    hint TEXT,
    branch TEXT,
    recipient_busy INTEGER,
    finished_at_ms INTEGER,
    remote_peer TEXT,
    remote_msg_uuid TEXT,
    turn_id TEXT,
    owner TEXT CHECK (owner IS NULL OR owner IN ('typed', 'pane'))
);
--> statement-breakpoint
INSERT INTO msg_deliveries_0359 (id, sender_workspace_id, sender_label, via, actor, on_behalf_of,
    target_workspace_id, target, delivered, at, body_sha256, badge, postal_msg_id, sender_address,
    sender_fingerprint, landed, summary, chatter_doc_id, state, attempts, woke, wake_ms,
    target_session_id, reason, hint, branch, recipient_busy, finished_at_ms, remote_peer,
    remote_msg_uuid, turn_id)
  SELECT id, sender_workspace_id, sender_label, via, actor, on_behalf_of,
    target_workspace_id, target, delivered, at, body_sha256, badge, postal_msg_id, sender_address,
    sender_fingerprint, landed, summary, chatter_doc_id, state, attempts, woke, wake_ms,
    target_session_id, reason, hint, branch, recipient_busy, finished_at_ms, remote_peer,
    remote_msg_uuid, turn_id
  FROM msg_deliveries;
--> statement-breakpoint
DROP TABLE IF EXISTS temp.msg_deliveries_0359_count;
--> statement-breakpoint
CREATE TEMP TABLE msg_deliveries_0359_count (same INTEGER NOT NULL CHECK (same = 1));
--> statement-breakpoint
INSERT INTO temp.msg_deliveries_0359_count (same)
  SELECT (SELECT COUNT(*) FROM msg_deliveries) = (SELECT COUNT(*) FROM msg_deliveries_0359);
--> statement-breakpoint
DROP TABLE temp.msg_deliveries_0359_count;
--> statement-breakpoint
DROP TABLE msg_deliveries;
--> statement-breakpoint
ALTER TABLE msg_deliveries_0359 RENAME TO msg_deliveries;
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS msg_deliveries_target ON msg_deliveries (target_workspace_id, at);
--> statement-breakpoint
CREATE UNIQUE INDEX IF NOT EXISTS msg_deliveries_postal_msg_id ON msg_deliveries (postal_msg_id) WHERE postal_msg_id IS NOT NULL;
--> statement-breakpoint
CREATE UNIQUE INDEX IF NOT EXISTS msg_deliveries_badge ON msg_deliveries (badge) WHERE badge IS NOT NULL;
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS msg_deliveries_sender ON msg_deliveries (sender_workspace_id, at);
--> statement-breakpoint
-- backfill: idempotent (only rows with no owner, or Postal rows with no
-- state, are touched; a second run changes nothing). On a database from
-- 0.47.5 or 0.47.6 there are no pane commands: only Postal states fill.
-- A row a pane command speaks for, in a pane state: the pane's.
UPDATE msg_deliveries SET owner = 'pane'
  WHERE owner IS NULL
    AND state IN ('held_in_pane', 'waiting_in_turn', 'accepted', 'refused', 'failed_unsent')
    AND EXISTS (SELECT 1 FROM pane_commands c WHERE c.delivery_id = msg_deliveries.id);
--> statement-breakpoint
-- backfill: a pane delivery a hand-back with no owner gave to the typed path.
UPDATE msg_deliveries SET owner = 'typed'
  WHERE owner IS NULL
    AND (state IS NULL OR state IN ('pending', 'held_at_prompt', 'typed_in', 'typed_in_busy'))
    AND EXISTS (SELECT 1 FROM pane_commands c WHERE c.delivery_id = msg_deliveries.id);
--> statement-breakpoint
-- backfill: a failed pane delivery is the pane's, unless its newest
-- command's kept text was being typed (the typed path's failure).
UPDATE msg_deliveries SET owner = CASE WHEN COALESCE((
      SELECT json_extract(c.body, '$.kept.typing') FROM pane_commands c
      WHERE c.delivery_id = msg_deliveries.id ORDER BY c.queued_at DESC, c.seq DESC LIMIT 1), 0) = 1
    THEN 'typed' ELSE 'pane' END
  WHERE owner IS NULL
    AND state = 'failed'
    AND EXISTS (SELECT 1 FROM pane_commands c WHERE c.delivery_id = msg_deliveries.id);
--> statement-breakpoint
-- backfill: a Postal message sent from here (its `landed` names the
-- outgoing item) takes the outbox's word.
UPDATE msg_deliveries SET state = CASE json_extract(landed, '$.state')
      WHEN 'delivered' THEN 'sent_remote'
      WHEN 'failed' THEN 'failed'
      ELSE 'queued_remote' END
  WHERE state IS NULL AND via = 'postal'
    AND json_valid(landed) AND json_extract(landed, '$.outgoing') IS NOT NULL;
--> statement-breakpoint
-- backfill: a Postal message received here: done is typed_in (0.47.6
-- wrote delivered = 1 when its landing finished, and it never goes back
-- to 0); not done yet is pending, so its stored file's landing settles it.
UPDATE msg_deliveries SET state = CASE WHEN delivered = 1 THEN 'typed_in' ELSE 'pending' END
  WHERE state IS NULL AND via = 'postal' AND postal_msg_id IS NOT NULL;
