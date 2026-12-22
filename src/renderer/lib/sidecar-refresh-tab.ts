// Per-window mark for a single-pane sidecar refresh.
//
// `sessions/v2/refresh` unregisters (SessionRemoved) then spawns
// (SessionAdded) for the same `tab-<paneGroupId>`. The HTTP response is
// not a fence: the broadcast is queued, and the renderer may apply
// SessionRemoved after `daemonCliPost` resolves. Clearing this mark in
// `finally` drops the strip tab with nothing left to put it back.
//
// The mark stays until that SessionRemoved has been applied and skipped.
// A spawn failure after unregister (`v2 spawn failed…`) is the opposite:
// SessionAdded will not arrive, so a remove that was already skipped must
// drop now, and one that has not arrived must still drop.
//
// A sidecar that can't resume (a model profile with no conversation, or one
// whose earlier conversation was not captured or is gone) still refreshes:
// the daemon answers `startedFresh: true` with a `freshReason`. That is a
// success with a notice, never an error (`sidecarRefreshNotice`).

import { harnessLabel } from '@/lib/pinned-harness'

export type SidecarRefreshOutcome =
  | { ok: true }
  | { ok: false; message: string }

export type SidecarRefreshVerdict = 'keep' | 'drop'

export type SessionRemovedTake = 'passthrough' | 'skip'

type Guard =
  | { phase: 'inflight'; removedSeen: boolean }
  | { phase: 'await-skip' }
  | { phase: 'await-drop' }

const guards = new Map<string, Guard>()

export type SidecarRefreshMark = 'none' | 'inflight' | 'await-skip' | 'await-drop'

/** `tab-<paneGroupId>` → pane group id. Anything else is not this path. */
export function paneGroupIdFromTabAgent(agentName: string): string | null {
  if (!agentName.startsWith('tab-')) return null
  const id = agentName.slice(4)
  return id.length > 0 ? id : null
}

export function sidecarRefreshMark(paneGroupId: string): SidecarRefreshMark {
  const guard = guards.get(paneGroupId)
  if (!guard) return 'none'
  if (guard.phase === 'inflight') return 'inflight'
  return guard.phase
}

export function resetSidecarRefreshGuards(): void {
  guards.clear()
}

/** Arm before the refresh POST. Replaces any previous mark for this pane. */
export function beginSidecarRefresh(paneGroupId: string): void {
  if (!paneGroupId) return
  guards.set(paneGroupId, { phase: 'inflight', removedSeen: false })
}

/**
 * Apply the POST result.
 * - success: keep. If the remove was already skipped, clear. If not, leave
 *   the mark so the late SessionRemoved is skipped once.
 * - `v2 spawn failed…`: drop now if the remove was skipped; otherwise the
 *   next SessionRemoved passes through (and is not skipped).
 * - 409/400 (`sidecar refresh has no resumable session`, `sidecar refresh
 *   has no provider session id`, `sidecar refresh would re-exec
 *   --session-id`, `This chat can't be restarted yet: …`, `agent_name
 *   required`, `cwd required`) and any other
 *   rejection: clear a waiting mark and keep. Do not leave a mark that
 *   would swallow a later real exit.
 */
export function settleSidecarRefresh(
  paneGroupId: string,
  outcome: SidecarRefreshOutcome,
): SidecarRefreshVerdict {
  const guard = guards.get(paneGroupId)
  if (!guard || guard.phase !== 'inflight') return 'keep'

  if (outcome.ok) {
    if (guard.removedSeen) guards.delete(paneGroupId)
    else guards.set(paneGroupId, { phase: 'await-skip' })
    return 'keep'
  }

  if (isSpawnFailure(outcome.message)) {
    if (guard.removedSeen) {
      guards.delete(paneGroupId)
      return 'drop'
    }
    guards.set(paneGroupId, { phase: 'await-drop' })
    return 'keep'
  }

  guards.delete(paneGroupId)
  return 'keep'
}

/**
 * `skip` — this refresh's SessionRemoved; caller must not change the strip.
 * `passthrough` — no skip owed (including a spawn failure whose remove has
 * not been applied yet). Caller runs the existing drop filter.
 */
export function takeSessionRemoved(paneGroupId: string): SessionRemovedTake {
  const guard = guards.get(paneGroupId)
  if (!guard) return 'passthrough'
  if (guard.phase === 'inflight') {
    guard.removedSeen = true
    return 'skip'
  }
  if (guard.phase === 'await-skip') {
    guards.delete(paneGroupId)
    return 'skip'
  }
  guards.delete(paneGroupId)
  return 'passthrough'
}

function isSpawnFailure(message: string): boolean {
  return message.startsWith('v2 spawn failed')
}

/** Why a refreshed sidecar started fresh (the daemon's `freshReason`). */
export type SidecarFreshReason =
  | 'profile_no_conversation'
  | 'conversation_not_captured'
  | 'conversation_missing'

/** The fields a sidecar answer carries about resuming (open-ended sidecars).
 *  Older servers send none of them. */
export interface SidecarResumeFacts {
  source?: string | null
  resumable?: boolean | null
  startedFresh?: boolean | null
  freshReason?: SidecarFreshReason | string | null
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v)
}

/** The harness id a command runs: its program's name without a path or
 *  a Windows program extension, in lower case (`/usr/bin/opencode run` →
 *  `opencode`, `C:\npm\AGY.CMD` → `agy`). Empty for none. */
export function harnessIdOfCommand(command: string | null | undefined): string {
  const first = (command ?? '').trim().split(/\s+/)[0] ?? ''
  return (first.split(/[/\\]/).pop() ?? first).replace(/\.(exe|cmd|bat)$/i, '').toLowerCase()
}

/**
 * The notice for a refresh answer that started the sidecar fresh, or null
 * when it resumed (or the server is older and says nothing). `harness` is
 * the sidecar's harness id, used when the answer does not name one.
 */
export function sidecarRefreshNotice(answer: unknown, harness: string | null | undefined): string | null {
  if (!isRecord(answer) || answer.startedFresh !== true) return null
  const named = [answer.harness, answer.cli, answer.provider].find(
    (v): v is string => typeof v === 'string' && v.trim().length > 0,
  )
  const id = (named ?? harness ?? '').trim()
  const who = id ? harnessLabel(id) : 'This agent'
  switch (answer.freshReason) {
    case 'profile_no_conversation':
      return `Started fresh: ${who} does not resume past conversations.`
    case 'conversation_not_captured':
      return 'Started fresh: its earlier conversation was not captured.'
    case 'conversation_missing':
      return 'Started fresh: its earlier conversation is gone.'
    default:
      return 'Started fresh: its earlier conversation was not carried over.'
  }
}
