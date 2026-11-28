// The words for the daemon's activity rows (prd-daemon-activity-and-thread-
// working-v1 RL14, DA31). The renderer only labels what the daemon decided;
// every DA31 reason has copy here, and `activity-copy.test.ts` fails on a
// reason in `crates/k2-core/src/activity/fixtures/reasons.json` that has
// none.

import type { ActivityDisplay, ActivityRow, OscHint } from '@/stores/session-events'

/** The daemon's `STALE_AFTER` (DA29): `unverifiable` starts this long after
 *  the last evidence. */
const STALE_AFTER_MS = 30 * 60 * 1000

/** One short word per display (RL14). `unverifiable` gets its minutes from
 *  `activityLabel`. */
export const DISPLAY_LABEL: Record<ActivityDisplay, string> = {
  working: 'working',
  monitoring: 'monitoring background tasks',
  waiting: 'needs you',
  unverifiable: 'no update',
  idle: 'idle',
}

/** Why a row shows what it shows (DA31), for tooltips. */
export const REASON_COPY: Record<string, string> = {
  turn_running: 'Working on a turn',
  tool_running: 'Running a tool',
  thinking: 'Thinking',
  waiting_permission: 'Waiting for your permission',
  waiting_question: 'Waiting for your answer',
  subagents_running: 'Subagents are still working',
  background_shell: 'A background command is running',
  monitor_running: 'A monitor is running',
  crons_scheduled: 'Scheduled tasks are set',
  owed_notification: 'Waiting for a background task to report',
  turn_done: 'Finished the turn',
  turn_failed: 'The turn failed',
  interrupted: 'Stopped by you',
  prompt_dismissed: 'You dismissed the prompt',
  permission_done: 'Permission answered',
  compacted: 'Compacted the conversation',
  session_boundary: 'Started a new conversation',
  idle_prompt: 'Waiting for your next message',
  transcript_turn_end: 'Finished the turn',
  agent_exited: 'The agent exited',
  pty_exited: 'The session ended',
  owed_expired: 'Stopped waiting for a background task',
  crons_cleared: 'Scheduled tasks cleared',
  child_done: 'Background work finished',
  stale_no_evidence: 'Nothing heard from the agent for a while',
  unconfirmed: 'Not heard from since the server started',
  stale: 'Nothing heard from the agent for a while',
  unbound_turn_end: 'Finished without replying here',
}

/** Whole minutes since the row's last evidence (for `unverifiable`). */
export function minutesWithoutUpdate(
  row: Pick<ActivityRow, 'evidenceAt' | 'staleSince'>,
  now: number,
  skewMs = 0,
): number {
  const from = row.evidenceAt ?? (row.staleSince !== null ? row.staleSince - STALE_AFTER_MS : null)
  if (from === null) return 0
  return Math.max(0, Math.floor((now + skewMs - from) / 60_000))
}

/** An agent pane session's row gone quiet past its silence window (S5b):
 *  its only evidence is the pane's own protocol, so
 *  `unverifiable` there means "possibly stuck", never a terminal's "No
 *  update". */
export function isPossiblyStuck(row: { display: ActivityDisplay; evidenceSource?: ActivityRow['evidenceSource'] }): boolean {
  return row.display === 'unverifiable' && row.evidenceSource === 'protocol'
}

/** A quiet spell as people read it: "2h 10m", "45m". */
export function quietFor(ms: number): string {
  const mins = Math.max(0, Math.floor(ms / 60_000))
  const h = Math.floor(mins / 60)
  const m = mins % 60
  return h > 0 ? `${h}h ${m}m` : `${m}m`
}

/** The possibly-stuck activity line. */
export function possiblyStuckLine(row: Pick<ActivityRow, 'evidenceAt' | 'staleSince'>, now: number, skewMs = 0): string {
  return `Possibly stuck: no update in ${quietFor(minutesWithoutUpdate(row, now, skewMs) * 60_000)}. It’s still running.`
}

/** The possibly-stuck chip's tooltip: the viewer's local
 *  short time of the last update, with the day when it was another day. */
export function possiblyStuckTooltip(row: Pick<ActivityRow, 'evidenceAt'>, now: number): string {
  if (row.evidenceAt === null) return 'No update for a while. It’s still running.'
  const at = new Date(row.evidenceAt)
  const time = at.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
  const sameDay = at.toDateString() === new Date(now).toDateString()
  const when = sameDay ? time : `${at.toLocaleDateString([], { weekday: 'short' })} ${time}`
  return `No update since ${when}. It’s still running.`
}

/** "working", "monitoring background tasks", "needs you", "idle", or
 *  "no update in 34m" (RL14). `confirmed: false` adds nothing. */
export function activityLabel(
  row: Pick<ActivityRow, 'display' | 'evidenceAt' | 'staleSince'>,
  now: number,
  skewMs = 0,
): string {
  if (row.display === 'unverifiable') return `no update in ${minutesWithoutUpdate(row, now, skewMs)}m`
  return DISPLAY_LABEL[row.display]
}

/** OSC 7501: words for a program's own report about itself. Always said
 *  as the terminal's claim, never as K2's status ("Needs permission" is
 *  never used: nothing here is verified). */
export const OSC_HINT_COPY: Record<OscHint['state'], string> = {
  working: 'Terminal reports busy',
  waiting: 'Terminal reports waiting',
  done: 'Terminal reports done',
  error: 'Terminal reports an error',
}

/** The unverified hint's words for an `idle` row ("Terminal reports busy
 *  (40%)"), or null: a row with any other display, or no hint, says
 *  nothing more. */
export function oscHintCopy(row: Pick<ActivityRow, 'display'> & { oscHint?: OscHint | null }): string | null {
  const h = row.oscHint
  if (row.display !== 'idle' || !h) return null
  const words = OSC_HINT_COPY[h.state]
  if (!words) return null
  return typeof h.progress === 'number' ? `${words} (${h.progress}%)` : words
}

/** "3 messages wait to be typed in", or null: a person may have to look at
 *  the terminal. */
export function heldCopy(row: { messagesHeld?: ActivityRow['messagesHeld'] }): string | null {
  const n = row.messagesHeld?.count ?? 0
  if (n <= 0) return null
  return n === 1 ? '1 message waits to be typed in' : `${n} messages wait to be typed in`
}

/** A row's tooltip: its label, then why, then (idle rows only) what its
 *  terminal reports, marked unverified. A pane row gone quiet reads as
 *  possibly stuck. */
export function activityTitle(
  row: Pick<ActivityRow, 'display' | 'evidenceAt' | 'staleSince' | 'reason' | 'messagesHeld'> & { oscHint?: OscHint | null; evidenceSource?: ActivityRow['evidenceSource'] },
  now: number,
  skewMs = 0,
): string {
  if (isPossiblyStuck(row)) return possiblyStuckLine(row, now, skewMs)
  const label = activityLabel(row, now, skewMs)
  const why = REASON_COPY[row.reason]
  const head = label.charAt(0).toUpperCase() + label.slice(1)
  const held = heldCopy(row)
  const said = why ? `${head} · ${why}` : head
  const hint = oscHintCopy(row)
  // A prompt is never timed out; one nothing has confirmed for a while (its
  // screen can't be read) says when it last was.
  if (row.display === 'waiting' && row.staleSince !== null) {
    const at = new Date(row.staleSince - STALE_AFTER_MS - skewMs).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
    return `${said}, last confirmed at ${at}${held ? ` · ${held}` : ''}`
  }
  const base = held ? `${said} · ${held}` : said
  return hint ? `${base} · ${hint} (unverified)` : base
}
