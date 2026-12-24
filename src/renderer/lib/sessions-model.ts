// The Sessions pane's rows, from three sources:
//
//   - the roster (`stores/session-roster.ts`): who is in the workspace, their
//     role, CLI, title and addresses;
//   - the activity view (`stores/activity.ts`), by the row's session, else
//     its agent name: what each one is doing now, and whether it needs the
//     person. That is the daemon's own Needs you, the one every agent row,
//     tab and ring reads (`lib/agent-status.ts`: a row whose display is
//     `waiting`), so it clears here when the daemon says the wait is over,
//     whichever client answered. The roster's own state word only paints
//     until the activity view is in: it is the daemon's word at the moment
//     the roster was read, and nothing updates it after;
//   - the unread store, by the row's Thread conversation: its unread count
//     and the choice / secret cards waiting on the person. A waiting card
//     is the amber waiting dot, as in every unread badge, never Needs you.
//
// Groups: Primary (the workspace's canonical session) first; then Sidecars,
// which holds `sidecar` rows and `chat` rows (an agent a person launched from
// the + menu is a sidecar to them); then Other (`worktree` and `heartbeat`),
// shown collapsed. `api` sessions are never listed. Within a group the
// roster's order (last activity first) is kept, and ended rows go last.

import { agentUnseenOutcome, rowForAgentName, type ScopeActivity } from '@/stores/activity'
import type { RosterRole, RosterRow } from '@/stores/session-roster'
import type { UnreadEntry } from '@/stores/unread'
import { harnessLabel } from '@/lib/pinned-harness'
import { friendlyModelLabel } from '@/lib/model-choices'
import { STATUS_COPY, WORKING_COPY } from '@/lib/agent-status'
import { primaryLabel } from '@/lib/primary-label'

/** The states a row can show, each with the nav's glyph and word:
 *  `monitoring` (only background work is left), `no-update` (nothing heard
 *  from the agent for a while: it may be stuck) and `failed` (its last turn
 *  failed, not looked at yet) are their own, never folded into Working or
 *  Idle. */
export type SessionState = 'working' | 'needs-you' | 'monitoring' | 'no-update' | 'failed' | 'idle' | 'asleep' | 'ended'
export type SessionKind = 'primary' | 'sidecar' | 'other'

export interface SessionItem {
  /** Stable key: the v2 agent name. */
  agentName: string
  kind: SessionKind
  role: RosterRole
  /** Primary: the workspace agent's own name (the Thread header's), else
   *  "Primary". Others: the session's handle (its label), else its CLI. */
  name: string
  address: string | null
  handle: string | null
  state: SessionState
  /** The state's word only, never what the agent is doing: "Working",
   *  "Needs you", "Monitoring", "No update", "Failed", "Idle 12m", "Asleep",
   *  "Ended". */
  stateText: string
  /** How long it has been working (shown beside line 2), or null. */
  age: string | null
  /** The AI tool the session runs (its CLI, else its preset), for the
   *  tool's icon; null when the roster names neither. */
  tool: string | null
  /** Line 2: the model as people say it ("Opus 5.5"), or a worktree's
   *  branch; null when the roster gives neither. Never the tool's name: the
   *  icon says that. */
  detail: string | null
  unread: number
  /** Choice / secret cards in its Thread waiting on the person (the unread
   *  store's `waiting`): the amber waiting dot, never Needs you. */
  waitingCards: number
  unreadMuted: boolean
  unseen: 'done' | 'failed' | null
  cli: string | null
  model: string | null
  paneGroupId: string | null
  conversationId: string | null
  sessionId: string | null
}

export interface SessionsModel {
  primary: SessionItem | null
  sidecars: SessionItem[]
  other: SessionItem[]
  /** Every listed row in display order. */
  all: SessionItem[]
  /** "3 of 8 sidecars", or null when the server gave no count. */
  footer: string | null
  needsYou: number
  working: number
}

export interface SessionsModelInput {
  rows: readonly RosterRow[]
  ended: readonly RosterRow[]
  sidecars: { live: number; cap: number } | null
  /** `supported`: the daemon's activity view is in (its snapshot), so a
   *  session with no row there has nothing going on. Absent or false: an
   *  older server or not loaded yet, and the roster's word paints. */
  activity: Pick<ScopeActivity, 'rows' | 'unseenDone'> & Partial<Pick<ScopeActivity, 'supported'>>
  /** The Thread conversation's read state (null: nothing unread). */
  unread: (conversationId: string) => UnreadEntry | null
  nowMs: number
  /** The workspace agent's own name, as the Thread header shows it under
   *  its picture (null or empty: not known yet). */
  primaryName?: string | null
}

/** The nav's word for a status ("Monitoring · Only background work is
 *  left" → "Monitoring"). */
function statusWord(s: 'needs-you' | 'monitoring' | 'no-update' | 'failed'): string {
  return STATUS_COPY[s].split(' · ')[0]
}

/** "<1m", "3m", "2h", "3d". */
export function shortAge(ms: number): string {
  const m = Math.floor(Math.max(0, ms) / 60_000)
  if (m < 1) return '<1m'
  if (m < 60) return `${m}m`
  const h = Math.floor(m / 60)
  if (h < 24) return `${h}h`
  return `${Math.floor(h / 24)}d`
}

/** Seconds or milliseconds → milliseconds (the daemon writes both). */
function toMs(t: number | null | undefined): number | null {
  if (typeof t !== 'number' || !Number.isFinite(t) || t <= 0) return null
  return t > 100_000_000_000 ? t : t * 1000
}

const LISTED: ReadonlySet<string> = new Set(['main', 'sidecar', 'chat', 'worktree', 'heartbeat'])

function kindOf(role: RosterRole): SessionKind {
  if (role === 'main') return 'primary'
  if (role === 'sidecar' || role === 'chat') return 'sidecar'
  return 'other'
}

function item(row: RosterRow, input: SessionsModelInput, ended: boolean): SessionItem {
  // By the row's own session first (a respawned agent can leave an older row
  // under the same name), then by its agent name.
  const live = ended ? null : (row.sessionId ? input.activity.rows.get(row.sessionId) : undefined) ?? rowForAgentName(input.activity, row.agentName)
  const read = row.conversationId ? input.unread(row.conversationId) : null
  const waitingCards = read?.waiting ?? 0
  const unseen = ended ? null : agentUnseenOutcome(input.activity, row.agentName, row.sessionId)
  // Needs you is the daemon's activity row and nothing else: the same
  // `waiting` the rollup counts for the nav's triangle and ring.
  let state: SessionState
  if (ended) state = 'ended'
  else if (live) {
    state =
      live.display === 'waiting'
        ? 'needs-you'
        : live.display === 'working'
          ? 'working'
          : live.display === 'monitoring'
            ? 'monitoring'
            : live.display === 'unverifiable'
              ? 'no-update'
              : 'idle'
  } else if (row.state === 'asleep') state = 'asleep'
  // With the activity view in, a session it holds no row for is doing
  // nothing: the roster's working / waiting was read before its row ended.
  else if (input.activity.supported) state = 'idle'
  else if (row.state === 'waiting') state = 'needs-you'
  else if (row.state === 'working') state = 'working'
  else state = 'idle'
  // A failed turn nobody has looked at yet outranks Monitoring, No update,
  // Idle and Asleep, in the nav's order: needs you > failed > monitoring > no
  // update > idle, and failed over a session that's gone (the nav's reaped).
  // (Working is a new turn: it stays Working.)
  if (unseen === 'failed' && (state === 'idle' || state === 'monitoring' || state === 'no-update' || state === 'asleep')) state = 'failed'

  const since = toMs(live ? live.turnStartedAt ?? live.lead.since : null)
  const lastActive = toMs(live?.evidenceAt ?? null) ?? toMs(row.lastActiveAt)
  const age = state === 'working' && since !== null ? shortAge(input.nowMs - since) : null
  const stateText =
    state === 'needs-you' || state === 'monitoring' || state === 'no-update' || state === 'failed'
      ? statusWord(state)
      : state === 'working'
        ? WORKING_COPY
        : state === 'ended'
          ? 'Ended'
          : state === 'asleep'
            ? 'Asleep'
            : lastActive !== null
              ? `Idle ${shortAge(input.nowMs - lastActive)}`
              : 'Idle'

  const cliLabel = row.cli ? harnessLabel(row.cli) : row.preset ? harnessLabel(row.preset) : ''
  const model = row.model?.trim() ? friendlyModelLabel(row.model) : null
  const detail = (row.role === 'worktree' ? row.branch?.trim() || null : null) ?? model
  const kind = kindOf(row.role)
  return {
    agentName: row.agentName,
    kind,
    role: row.role,
    name: kind === 'primary' ? primaryLabel(input.primaryName) : row.handle ?? (cliLabel || row.agentName),
    address: row.address,
    handle: row.handle,
    state,
    stateText,
    age,
    tool: row.cli || row.preset || null,
    detail,
    unread: read?.unread ?? 0,
    waitingCards,
    unreadMuted: read?.muted ?? false,
    unseen,
    cli: row.cli,
    model: row.model ?? null,
    paneGroupId: row.paneGroupId,
    conversationId: row.conversationId,
    sessionId: row.sessionId,
  }
}

/** From this limit on it's only a stop, not something to count against. */
const LIMIT_WORTH_NAMING = 100

/** "3 of 8 sidecars"; when more run than the limit allows (it was lowered
 *  after they started), "12 sidecars (limit 8)" instead of "12 of 8". With no
 *  working limit (the default), "3 sidecars". */
export function sidecarsFooter(live: number, cap: number): string {
  if (cap >= LIMIT_WORTH_NAMING && live <= cap) return live === 1 ? '1 sidecar' : `${live} sidecars`
  return live > cap ? `${live} sidecars (limit ${cap})` : `${live} of ${cap} sidecars`
}

export function buildSessionsModel(input: SessionsModelInput): SessionsModel {
  let primary: SessionItem | null = null
  const sidecars: SessionItem[] = []
  const other: SessionItem[] = []
  const place = (it: SessionItem): void => {
    if (it.kind === 'primary') primary ??= it
    else if (it.kind === 'sidecar') sidecars.push(it)
    else other.push(it)
  }
  const seen = new Set<string>()
  for (const r of input.rows) {
    if (seen.has(r.agentName) || !LISTED.has(r.role)) continue
    seen.add(r.agentName)
    place(item(r, input, false))
  }
  for (const r of input.ended) {
    if (seen.has(r.agentName) || !LISTED.has(r.role)) continue
    seen.add(r.agentName)
    place(item(r, input, true))
  }
  const all = [...(primary ? [primary] : []), ...sidecars, ...other]
  return {
    primary,
    sidecars,
    other,
    all,
    footer: input.sidecars ? sidecarsFooter(input.sidecars.live, input.sidecars.cap) : null,
    needsYou: all.filter((s) => s.state === 'needs-you').length,
    working: all.filter((s) => s.state === 'working').length,
  }
}
