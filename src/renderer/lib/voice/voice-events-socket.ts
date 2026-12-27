// `WS /cli/voice/events` (prd-voice-chat-only-members-v1 §6.3, D6): a
// server's `voice_rooms_changed {rev}` on a socket of its own. A Voice &
// Chat only login never gets the app socket (`/cli/sessions/events` is a
// Member route), so its headset section hears room changes here. The
// daemon sends only `{"kind":"voice_rooms_changed","rev":n}` and pings.
//
// Kept minimal: one socket per subscription, reconnect with a widening
// pause, and after a few failures in a row that never opened one try a minute
// (the voice list's own look every 60 s covers that server meanwhile). Nobody
// waits out a pause once the network is there again or the window comes to the
// front. Every close reaches the pool, so a kick (4001) or a revoked session
// reads as one.

import type { ServerScope } from '@/kessel/server-scope'
import { withCliTokenQuery } from '@/web/session-token'
import { notePoolSocketClose } from '@/lib/pool-hooks'
import { onBackOnline, remakeAfterSleep } from '@/lib/back-online'
import { openQueuedWebSocket } from '@/lib/grid-dial-queue'

export const VOICE_EVENTS_PATH = '/cli/voice/events'

/** Pauses before each reconnect, then the last one repeats. */
export const VOICE_EVENTS_RETRY_MS = [2_000, 5_000, 15_000, 30_000] as const

/** Failures in a row (never opened) before the socket slows down. */
export const VOICE_EVENTS_MAX_DEAD_TRIES = 4

/** The pause between tries once it has slowed down. */
export const VOICE_EVENTS_SLOW_RETRY_MS = 60_000

/** `{kind: 'voice_rooms_changed', rev}` → the rev (null when absent); any
 *  other frame → undefined. */
export function voiceRoomsRev(data: unknown): number | null | undefined {
  if (typeof data !== 'string') return undefined
  let v: unknown
  try {
    v = JSON.parse(data)
  } catch {
    return undefined
  }
  if (!v || typeof v !== 'object') return undefined
  const { kind, rev } = v as { kind?: unknown; rev?: unknown }
  if (kind !== 'voice_rooms_changed') return undefined
  return typeof rev === 'number' && Number.isFinite(rev) ? rev : null
}

export interface VoiceEventsDeps {
  /** MS70: real sockets dial through the server's queue. */
  open: (url: string, scope: ServerScope, signal: AbortSignal) => WebSocket | Promise<WebSocket>
  setTimer: (fn: () => void, ms: number) => unknown
  clearTimer: (t: unknown) => void
  /** The window came to the front. Returns the stop. */
  onFront: (fn: () => void) => () => void
}

function onWindowFront(fn: () => void): () => void {
  if (typeof window === 'undefined') return () => {}
  const look = (): void => {
    if (document.visibilityState === 'visible') fn()
  }
  document.addEventListener('visibilitychange', look)
  window.addEventListener('focus', look)
  return () => {
    document.removeEventListener('visibilitychange', look)
    window.removeEventListener('focus', look)
  }
}

const realDeps: VoiceEventsDeps = {
  open: (url, scope, signal) => openQueuedWebSocket(scope, url, { signal }),
  setTimer: (fn, ms) => setTimeout(fn, ms),
  clearTimer: (t) => clearTimeout(t as ReturnType<typeof setTimeout>),
  onFront: onWindowFront,
}

/** Listen to `scope`'s voice events. Returns the unsubscribe. */
export function subscribeVoiceEvents(
  scope: ServerScope,
  fn: (rev: number | null) => void,
  deps: VoiceEventsDeps = realDeps,
): () => void {
  let stopped = false
  const gone = new AbortController()
  let ws: WebSocket | null = null
  let timer: unknown = null
  let tries = 0
  let deadTries = 0

  const schedule = (): void => {
    if (stopped) return
    const ms =
      deadTries >= VOICE_EVENTS_MAX_DEAD_TRIES
        ? VOICE_EVENTS_SLOW_RETRY_MS
        : VOICE_EVENTS_RETRY_MS[Math.min(tries, VOICE_EVENTS_RETRY_MS.length - 1)]
    tries += 1
    timer = deps.setTimer(() => {
      timer = null
      void connect()
    }, ms)
  }

  const connect = async (): Promise<void> => {
    if (stopped) return
    let url: string
    try {
      const [base, creds] = await Promise.all([scope.wsBase(), scope.creds()])
      url = withCliTokenQuery(`${base}${VOICE_EVENTS_PATH}`, creds.token)
    } catch (err) {
      console.warn(`[voice-events] ${scope.hostKey}: no address yet:`, err)
      deadTries += 1
      schedule()
      return
    }
    if (stopped) return
    let opened = false
    let sock: WebSocket
    try {
      sock = await deps.open(url, scope, gone.signal)
    } catch (err) {
      if (stopped) return
      console.warn(`[voice-events] ${scope.hostKey}: dial failed:`, err)
      deadTries += 1
      schedule()
      return
    }
    if (stopped) {
      sock.close()
      return
    }
    ws = sock
    sock.onopen = () => {
      opened = true
      tries = 0
      deadTries = 0
    }
    sock.onmessage = (ev: MessageEvent) => {
      const rev = voiceRoomsRev(ev.data)
      if (rev !== undefined) fn(rev)
    }
    sock.onclose = (ev: CloseEvent) => {
      if (ws === sock) ws = null
      notePoolSocketClose(scope.hostKey, ev.code)
      if (!opened) deadTries += 1
      schedule()
    }
  }

  /** Only a pause is cut short: a try under way goes on. */
  const now = (): void => {
    if (timer === null) return
    deps.clearTimer(timer)
    timer = null
    void connect()
  }
  const letGo = (): void => {
    if (!ws) return
    ws.onclose = null
    ws.close()
    ws = null
  }

  void connect()
  const offs = [
    onBackOnline(() => {
      tries = 0
      deadTries = 0
      now()
    }),
    // One try; a server that has no such line is asked no faster for it.
    deps.onFront(now),
    remakeAfterSleep({
      line: () => (scope.isRemote ? ws : null),
      background: () => true,
      remake: () => {
        letGo()
        void connect()
      },
    }),
  ]
  return () => {
    stopped = true
    for (const off of offs) off()
    gone.abort()
    if (timer !== null) deps.clearTimer(timer)
    letGo()
  }
}
