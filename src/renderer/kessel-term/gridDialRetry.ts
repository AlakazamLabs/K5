// Grid-WS connect-with-retry for TerminalPane's openGridWs (0.37.7),
// moved out of TerminalPane.tsx unchanged.
//
// Smooths the install-relaunch race where the renderer mounts before the
// daemon has finished binding its WS port (or before its credentials file
// has settled). Pre-fix the renderer surfaced "ws error" on the user's tab
// and they had to right-click → reload to recover. Now we retry up to a
// deadline with exponential backoff — most real install-relaunch races
// resolve in 1-2 retries (~250-750ms).
//
// We DON'T retry forever. If after the deadline the WS still can't
// connect, the caller surfaces the error so the user knows something's
// actually wrong — but a transient race doesn't bubble up.

import type { MutableRefObject } from 'react'

import {
  gridDialBackoffRemainingMs,
  openQueuedGridWebSocket,
} from '@/lib/grid-dial-queue'
import type { ServerScope } from '@/kessel/server-scope'

const WS_BOOT_DEADLINE_MS = 8_000
const WS_RESOURCE_DEADLINE_MS = 24_000

/** A pane's dial for one session. It outlives a change of what is on screen:
 *  nearly open, starting over would only be slower. */
export interface GridDial {
  sessionId: string
  abort: AbortController
  /** Since when somebody has waited for it: the deadline counts from here. */
  since: number
  /** Between two tries: nothing is lost by starting over. */
  resting: boolean
}

/** The pane came to ask for `sessionId` again. True: `dial` goes on, for
 *  whoever waits from now. */
export function keepsGridDial(dial: GridDial | null, sessionId: string | null): boolean {
  if (!dial || dial.sessionId !== sessionId || dial.abort.signal.aborted || dial.resting) return false
  dial.since = performance.now()
  return true
}

export interface GridDialRetryOptions {
  scope: ServerScope
  /** The grid socket URL (session, token, `proto=k1`). */
  url: string
  /** The pane no longer wants this socket (hidden, session changed,
   *  unmounted): abandon the attempt. */
  isStale: () => boolean
  /** The pane is kept out of sight: what is on screen dials first. */
  background: () => boolean
  /** Aborted when the pane doesn't want it (gone, parked) or dials anew. */
  dial: GridDial
  /** The pane's current socket: detached and closed once this dial gets
   *  its slot (never before). */
  wsRef: MutableRefObject<WebSocket | null>
  perfLog: (stage: string, extra?: Record<string, unknown>) => void
  /** When the pane started opening (for the `ws_open` breadcrumb). */
  openedAt: number
  /** Runs before every attempt. */
  onAttempt: () => void
}

export type GridDialResult =
  | { kind: 'open'; ws: WebSocket }
  /** Past the deadline: the caller shows the error. */
  | { kind: 'gave-up' }
  /** Stale or aborted: the caller just returns. */
  | { kind: 'abandoned' }

/** Between two tries; over at once when the dial is taken back. */
async function rest(dial: GridDial, ms: number): Promise<void> {
  const { signal } = dial.abort
  dial.resting = true
  await new Promise<void>((resolve) => {
    const done = (): void => {
      clearTimeout(timer)
      signal.removeEventListener('abort', done)
      resolve()
    }
    const timer = setTimeout(done, ms)
    signal.addEventListener('abort', done, { once: true })
  })
  dial.resting = false
}

/** Dial the grid socket, retrying with backoff until it is OPEN, the
 *  pane no longer wants it, or the deadline passes. */
export async function dialGridWsWithRetry(o: GridDialRetryOptions): Promise<GridDialResult> {
  const { isStale, perfLog, dial } = o
  const { signal } = dial.abort
  let wsAttempt = 0
  let resourcePressure = false
  const giveUpDeadlineMs = () =>
    resourcePressure ? WS_RESOURCE_DEADLINE_MS : WS_BOOT_DEADLINE_MS
  const giveUp = (elapsedMs: number): GridDialResult => {
    perfLog('ws_giveup', {
      attempts: String(wsAttempt),
      elapsed_ms: Math.round(elapsedMs).toString(),
    })
    return { kind: 'gave-up' }
  }
  while (true) {
    if (isStale() || signal.aborted) return { kind: 'abandoned' }
    wsAttempt += 1
    o.onAttempt()
    let candidate: WebSocket
    try {
      candidate = await openQueuedGridWebSocket(o.scope, o.url, {
        isCancelled: () => isStale() || signal.aborted,
        signal,
        background: o.background,
        beforeDial: () => {
          const prior = o.wsRef.current
          if (!prior) return
          try {
            prior.onopen = null
            prior.onmessage = null
            prior.onerror = null
            prior.onclose = null
          } catch {
            /* ignore */
          }
          o.wsRef.current = null
          if (prior.readyState !== WebSocket.CLOSED) {
            try {
              prior.close()
            } catch {
              /* ignore */
            }
          }
        },
      })
    } catch (err) {
      if (isStale() || signal.aborted) return { kind: 'abandoned' }
      if (err instanceof Error && err.message === 'grid-dial-aborted') return { kind: 'abandoned' }
      // Any failed queued dial (constructor throw, timeout, lost
      // network) — leftover backoff may already be 0 after we waited
      // it out, so latch on the failure itself.
      resourcePressure = true
      const elapsedMs = performance.now() - dial.since
      if (elapsedMs > giveUpDeadlineMs()) return giveUp(elapsedMs)
      const extra = gridDialBackoffRemainingMs(o.scope, Date.now(), o.background())
      const delayMs = Math.max(
        extra,
        Math.min(250 * 2 ** Math.min(wsAttempt - 1, 3), 2000),
      )
      perfLog('ws_retry', {
        attempt: String(wsAttempt),
        delay_ms: String(delayMs),
        elapsed_ms: Math.round(elapsedMs).toString(),
      })
      await rest(dial, delayMs)
      continue
    }
    if (isStale()) {
      if (candidate.readyState !== WebSocket.CLOSED) candidate.close()
      return { kind: 'abandoned' }
    }
    if (candidate.readyState === WebSocket.OPEN) {
      perfLog('ws_open', {
        elapsed_ms: (performance.now() - o.openedAt).toFixed(1),
        attempts: String(wsAttempt),
      })
      return { kind: 'open', ws: candidate }
    }
    // Connect failed — back off and retry within the boot
    // deadline. Beyond the deadline, surface the error.
    const elapsedMs = performance.now() - dial.since
    if (elapsedMs > giveUpDeadlineMs()) return giveUp(elapsedMs)
    const delayMs = Math.min(250 * 2 ** Math.min(wsAttempt - 1, 3), 2000)
    perfLog('ws_retry', {
      attempt: String(wsAttempt),
      delay_ms: String(delayMs),
      elapsed_ms: Math.round(elapsedMs).toString(),
    })
    await rest(dial, delayMs)
  }
}
