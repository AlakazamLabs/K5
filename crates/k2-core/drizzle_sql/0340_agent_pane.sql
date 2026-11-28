-- 0340: the agent pane (§3.3, §6, §9, §13 S1). Every pane column is in this
-- one file. Stores: k2-core `pane::sessions`, `pane::commands`. Nothing
-- writes `pane_approvals`.
--
-- `pane_sessions`: one row per pane session. The pane-session flag (a row
-- that is not `dead`), the link's credential and the reaper's stored state.
-- - `claim_hash` and `secret_hash` are SHA-256 hashes, never the claim or
--   the secret. `claim_voided_at` is set when the claim is redeemed, when
--   the PTY exits, or when the session dies.
-- - `pty_pid` and `pty_start_time` are the PTY child the daemon started,
--   recorded at spawn, for the peer check on every `/pane/*` call.
-- - `launch_spec` is the LaunchSpec JSON the spawn choke point writes; hello hands it
--   to the pane. It is cleared when the session dies.
-- - `state`: starting (spawned, no hello yet), live, stalled (no poll for
--   45 s while the PTY child is alive: the link is quiet, the agent may well
--   be working; the pane's next call makes it live again), raw (the
--   vendor's own app runs in the PTY; no poll clock) or dead (the PTY
--   exited, or the session was ended on purpose).
-- - `next_*`: a takeover pending (a new pane run spawned while the current
--   one is live): its claim and secret hashes, run id and PTY child, and
--   the highest event number it has sent, and the contract version it
--   speaks (S4a: copied to `contract_version` at the promotion). The current run stays current
--   until the new run's agent is ready. `prev_*`: the run it took over
--   from, answered 409 `stale_pane`. `current_exited_at`: the current run's
--   PTY child exited while a takeover was pending. `next_minted_at`: when
--   the pending takeover was minted (one that never records its PTY child
--   within the boot grace is cancelled). `next_launch_spec` and
--   `next_harness`: the pending takeover's own LaunchSpec and harness,
--   which hello hands the run taking over; they become `launch_spec` and
--   `harness` only at the hand-over, so a takeover that fails never
--   changes the current run's. `takeover_seq_high`: the highest
--   event number any takeover was given, kept when one is cancelled or
--   replaced, so the next one never reuses a number the sinks have seen.
--   A dead session keeps `next_pty_*`, so a pane taking over when it ended
--   is told it ended too.
-- - `last_event_seq`, `last_event_at_ms`, `turn_in_flight`: what the link
--   has handled, which the reaper reads (§6.3a). `last_out_of_turn_at_ms`:
--   the newest event that arrived with no turn in flight (a `session_item`;
--   cleared when a turn starts), the reaper's out-of-turn half.
--   `turn_ended_at_ms`: when its last turn ended. Events outside a turn
--   spare an idle session only within two silence windows of the later of
--   this and the moment its run was bound (`claim_voided_at`).
--   `stuck_noted_since`: the "one note per stuck spell" mark, the start of
--   the silent spell that was noted (its `last_event_at_ms`), so a restart
--   never notes the same spell twice and a new event starts a new spell.
-- - `next_command_seq`: the number the next queued command gets.
-- - `vendor_session_id`: the vendor's own session id, from the pane's
--   `session` event (S8 resumes it); `agent_ready_at`: when the first
--   `session` event arrived, the agent's handshake done (it ends the
--   `starting` delivery state).
-- Times are Unix milliseconds.
CREATE TABLE IF NOT EXISTS pane_sessions (
  session_id TEXT PRIMARY KEY NOT NULL,
  harness TEXT,
  pane_run_id TEXT,
  contract_version INTEGER,
  launch_spec TEXT,
  claim_hash TEXT,
  secret_hash TEXT,
  claim_voided_at INTEGER,
  pty_pid INTEGER,
  pty_start_time INTEGER,
  state TEXT NOT NULL DEFAULT 'starting' CHECK (state IN ('starting', 'live', 'stalled', 'raw', 'dead')),
  state_reason TEXT,
  last_event_seq INTEGER NOT NULL DEFAULT 0,
  next_command_seq INTEGER NOT NULL DEFAULT 1,
  last_event_at_ms INTEGER,
  last_poll_at_ms INTEGER,
  turn_in_flight TEXT,
  stuck_noted_since INTEGER,
  last_out_of_turn_at_ms INTEGER,
  turn_ended_at_ms INTEGER,
  vendor_session_id TEXT,
  agent_ready_at INTEGER,
  next_claim_hash TEXT,
  next_secret_hash TEXT,
  next_run_id TEXT,
  next_pty_pid INTEGER,
  next_pty_start_time INTEGER,
  next_last_event_seq INTEGER,
  next_contract_version INTEGER,
  prev_secret_hash TEXT,
  prev_run_id TEXT,
  prev_pty_pid INTEGER,
  prev_pty_start_time INTEGER,
  current_exited_at INTEGER,
  next_minted_at INTEGER,
  next_launch_spec TEXT,
  next_harness TEXT,
  takeover_seq_high INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS pane_sessions_by_state ON pane_sessions (state);
--> statement-breakpoint
-- `pane_commands`: the durable queue behind `GET /pane/commands`, one row
-- per command, numbered per session. `body` is the command's JSON; it is
-- cleared (NULL) when the command reaches a terminal state (accepted,
-- turn_started, refused, failed), so message text does not stay here; the
-- text lives in its source. `sent_at` set with `acked_at` empty means
-- "sent, never acknowledged". `sent_run_id` is the pane run it was sent
-- to: a poll from that same run at or below its number proves the run
-- never received it, so it is served to that run again (the pane dedups by
-- number); it is never served to another run. Terminal rows older than
-- 30 days are deleted by a daily sweep. The poll's queries are served by
-- the primary key (session_id, seq); no other index is needed for them.
-- `sinks_told` (S4a): 1 once the daemon's sinks have heard the command's
-- current state. The settle function sets it to 0 with every move, in the
-- same transaction; the sinks' worker sets it back to 1 when it has done
-- what that state asks (woken the sender, a late-failure notice, a typed
-- fallback). A daemon that dies in between finds the 0 at boot and
-- finishes the work. Default 1: a row queued, and never moved, has
-- nothing to tell.
CREATE TABLE IF NOT EXISTS pane_commands (
  session_id TEXT NOT NULL,
  seq INTEGER NOT NULL,
  kind TEXT NOT NULL,
  delivery_id TEXT,
  source TEXT,
  body TEXT,
  state TEXT NOT NULL DEFAULT 'queued' CHECK (state IN ('queued', 'starting', 'accepted', 'turn_started', 'waiting_in_turn', 'refused', 'failed')),
  state_reason TEXT,
  error_kind TEXT,
  turn_id TEXT,
  queued_at INTEGER NOT NULL,
  sent_at INTEGER,
  sent_run_id TEXT,
  acked_at INTEGER,
  sinks_told INTEGER NOT NULL DEFAULT 1 CHECK (sinks_told IN (0, 1)),
  PRIMARY KEY (session_id, seq)
);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS pane_commands_by_delivery ON pane_commands (delivery_id) WHERE delivery_id IS NOT NULL;
--> statement-breakpoint
-- `pane_approvals`: an open vendor approval request and its "waiting on
-- this" card, durable across a daemon restart (§9 step 7). Nothing writes it.
CREATE TABLE IF NOT EXISTS pane_approvals (
  session_id TEXT NOT NULL,
  request_id TEXT NOT NULL,
  card_id TEXT,
  turn_id TEXT,
  item_id TEXT,
  options TEXT,
  true_stop INTEGER NOT NULL DEFAULT 0,
  state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'answered', 'closed')),
  answer TEXT,
  answered_by TEXT,
  asked_at INTEGER NOT NULL,
  closed_at INTEGER,
  PRIMARY KEY (session_id, request_id)
);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS pane_approvals_by_card ON pane_approvals (card_id) WHERE card_id IS NOT NULL;
--> statement-breakpoint
-- `pane_held_fires`: a heartbeat fire an agent pane holds (S4b), keyed by
-- its occurrence's delivery id, with what its settle needs across a daemon
-- restart: the catch-up slot it recovers, and a mail digest's notice ids
-- (marked digested only once the agent takes the wake; a failure leaves
-- them pending for the next fire). Deleted when the occurrence settles.
CREATE TABLE IF NOT EXISTS pane_held_fires (
  delivery_id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL,
  name TEXT NOT NULL,
  catchup_of TEXT,
  digest_ids TEXT,
  created_at INTEGER NOT NULL
);
--> statement-breakpoint
-- A delivery's exact state (§6.1) on its `msg_deliveries` row: 0355's
-- `state` (its CHECK names the pane's held_in_pane, waiting_in_turn,
-- accepted and refused) and `reason` say what and why; 0340 adds only the
-- turn a delivery became. Added, not rebuilt: the table and its `via`
-- CHECK stay as 0310 made them.
ALTER TABLE msg_deliveries ADD COLUMN turn_id TEXT;
--> statement-breakpoint
-- The workspace's agent-pane override (§8): '' follows the server
-- setting, 'on' or 'off' overrides it. The toggle (`pane::toggle`) reads it.
ALTER TABLE projects ADD COLUMN use_agent_pane TEXT NOT NULL DEFAULT '' CHECK (use_agent_pane IN ('', 'on', 'off'));
--> statement-breakpoint
-- S5b: the pinned chat's id as an agent pane of this workspace reported it
-- (`pane::write_back`). While it equals the pin and the pin's harness is
-- the pane's, the resolver resumes the pin with no read of the vendor's
-- files; a resume that the agent then can't do clears it, so the next
-- launch takes the missing-chat path.
ALTER TABLE workspace_sessions ADD COLUMN pane_session_id TEXT;
--> statement-breakpoint
-- The mark follows its pin: any write that moves the pin to another id
-- (a person's pick, a refresh, a canonical swap, any later writer) drops
-- it, so a pin that later comes back to that id is checked on disk again.
-- A rebuild of `workspace_sessions` must create this trigger again.
CREATE TRIGGER IF NOT EXISTS workspace_sessions_pane_mark_follows_the_pin
AFTER UPDATE OF session_id ON workspace_sessions
WHEN NEW.pane_session_id IS NOT NULL AND NEW.session_id IS NOT OLD.session_id
BEGIN
    UPDATE workspace_sessions SET pane_session_id = NULL WHERE id = NEW.id;
END;
