/**
 * Cap concurrent daemon WS *handshakes* (CONNECTING only).
 * Burst-fail backs off every pane so heal timers cannot thrash.
 *
 * Remote WSS through the tunnel used to die if we fan out (WKWebView
 * "Insufficient resources", 0.40.97). Max 1 made two Projects panes
 * paint in series (~800ms + ~800ms). Two at a time is enough for a
 * dashboard and still far under the old 4+ storm. Local loopback is
 * cheap — allow more so a split layout looks simultaneous.
 *
 * Home M2 (MS25, MS70): the queue is per SERVER, keyed by host key (the
 * primary scope and a pinned scope for the same server share one queue).
 * Each server has its own in-flight count, failure burst and backoff, and
 * its own max (2 remote / 4 local). One window-wide cap of 4 bounds every
 * REMOTE handshake across all servers, so a dead or busy B never takes
 * more than its share and never stalls A or C. A window that only dials
 * its own server behaves exactly as before (2 on a remote, 4 on local).
 *
 * Every daemon socket kind dials through here, not only grids:
 * `openQueuedGridWebSocket` waits for OPEN and hands back an open socket;
 * `openQueuedWebSocket` (events, overlay, transcript, chatter) holds the
 * slot only while the socket is CONNECTING and hands the socket back at
 * once, so callers keep their own onopen/onclose handling.
 *
 * 0.47.7: ten chats are kept out of sight, three sockets each, and they all
 * ask again when a server comes back. What is on screen goes first: a dial
 * that says `background` waits for every one that doesn't, never holds a
 * server's last place, and its failures hold up only others like it. Asked
 * each time a place is given, so a switch changes the order
 * (`lib/dial-order.ts`).
 *
 * A dial belongs to whoever asked for it, and `signal` is how they take it
 * back: aborted as they go (unmounted, parked, unsubscribed), it leaves the
 * queue, or its handshake is closed and its place is free at once. It is
 * required, so that no caller forgets. What the app took back itself says
 * nothing about the server: it counts as no failure and no stale token.
 */

import type { ServerScope } from '@/kessel/server-scope'
import { markLocalDaemonCredsStale } from '@/kessel/daemon-ws'
import { onBackOnline } from '@/lib/back-online'
import { onDialOrder } from '@/lib/dial-order'

/** Close codes that say nothing about the daemon: ours (`close(1000)`, or
 *  `close()` with no code, which reads 1005). */
const CLEAN_CLOSE_CODES: ReadonlySet<number> = new Set([1000, 1005])

/**
 * 0.46.15: a LOCAL socket that drops (abnormal close) or whose upgrade is
 * refused may mean the daemon restarted and minted a new token (every
 * update does). Mark the cached local creds stale so the reconnect that
 * follows reads the port + token again (one shared read,
 * `getLocalDaemonWs`). A remote scope's creds come from its login, not
 * from the files: untouched.
 */
const takenBack = new WeakSet<WebSocket>()

function watchLocalSocket(scope: ServerScope, ws: WebSocket): void {
  if (scope.isRemote || typeof ws.addEventListener !== 'function') return
  ws.addEventListener('close', (ev) => {
    if (takenBack.has(ws)) return
    const code = (ev as CloseEvent).code
    if (typeof code !== 'number' || !CLEAN_CLOSE_CODES.has(code)) markLocalDaemonCredsStale()
  })
}

export const MAX_CONCURRENT_DIALS = 2
export const MAX_CONCURRENT_DIALS_LOCAL = 4
/** MS25: remote handshakes in flight across every server in this window. */
export const MAX_CONCURRENT_REMOTE_DIALS_WINDOW = 4
export const FAIL_BURST_WINDOW_MS = 3_000
export const FAIL_BURST_COUNT = 3
export const BACKOFF_MS = 8_000
/** Bound limbo CONNECTING so two hung dials cannot freeze the app. */
export const HANDSHAKE_TIMEOUT_MS = 4_000
/** And for one the caller holds while it connects (`openQueuedWebSocket`): no
 *  answer in this long and it is closed. The browser doesn't do that (WebKit
 *  was still connecting after four minutes to a server that took the line and
 *  said nothing), and until it is closed nobody dials again: the Thread on
 *  screen would get nothing new. Longer with every one in a row that a server
 *  leaves unanswered, so that a slow one gets through; from the start again
 *  once one opens. */
export const UNANSWERED_MS = [6_000, 12_000, 24_000, 30_000] as const
/** What isn't on screen has this long at least: nobody is waiting for it. */
export const UNANSWERED_BACKGROUND_MS = 12_000

interface FailBurst {
  backoffUntil: number
  recentFails: number[]
}

interface ScopeDialState {
  inflight: number
  /** Dials for what is on screen that failed: these hold up every dial. */
  shown: FailBurst
  /** Those of `background` dials: these hold up only `background` ones. */
  background: FailBurst
  /** Handshakes in a row that were never answered: on screen, and not. */
  unanswered: { shown: number; background: number }
}

type IsBackground = () => boolean
const ON_SCREEN: IsBackground = () => false

interface Waiter {
  scope: ServerScope
  background: IsBackground
  grant: (slot: DialSlot) => void
}

/** Remote handshakes in flight across all servers (the window cap). */
let remoteInflight = 0
const waiters: Waiter[] = []
/** While anybody waits, the queue is looked at again within this, whatever
 *  else would have done it. */
export const LOOK_AGAIN_MS = 5_000
/** Runs when the first backoff somebody waits for is over. */
let backoffTimer: ReturnType<typeof setTimeout> | null = null
const scopeStates = new Map<string, ScopeDialState>()
let maxOverrideForTests: number | null = null

/** The queue key: the server, not the scope object. */
function queueKey(scope: ServerScope): string {
  return scope.hostKey
}

function stateForKey(key: string): ScopeDialState {
  let st = scopeStates.get(key)
  if (!st) {
    st = { inflight: 0, shown: { backoffUntil: 0, recentFails: [] }, background: { backoffUntil: 0, recentFails: [] }, unanswered: { shown: 0, background: 0 } }
    scopeStates.set(key, st)
  }
  return st
}

function stateFor(scope: ServerScope): ScopeDialState {
  return stateForKey(queueKey(scope))
}

export function resetGridDialQueueForTests(): void {
  remoteInflight = 0
  waiters.length = 0
  if (backoffTimer !== null) clearTimeout(backoffTimer)
  backoffTimer = null
  scopeStates.clear()
  hanging.clear()
  overdue.clear()
  maxOverrideForTests = null
}

/** Test seam: override the per-server cap (both remote and local). */
export function setGridDialMaxForTests(n: number | null): void {
  maxOverrideForTests = n
}

/** Test seam: handshakes in flight for one server, or (null) every remote
 *  handshake in this window plus every local one. */
export function gridDialInflightForTests(scope: ServerScope | null): number {
  if (scope === null) {
    let total = 0
    for (const st of scopeStates.values()) total += st.inflight
    return total
  }
  return stateFor(scope).inflight
}

/** Test seam: remote handshakes in flight across all servers. */
export function remoteDialInflightForTests(): number {
  return remoteInflight
}

/** A clock nobody sets (a correction would hold everything up for as long). */
const clock = (): number => performance.now()

export function gridDialBackoffRemainingMs(scope: ServerScope, now = clock(), background = false): number {
  const st = stateFor(scope)
  return Math.max(0, st.shown.backoffUntil - now, background ? st.background.backoffUntil - now : 0)
}

export function noteGridDialFailure(scope: ServerScope, now = clock(), background = false): void {
  const burst = stateFor(scope)[background ? 'background' : 'shown']
  burst.recentFails.push(now)
  while (burst.recentFails.length > 0 && now - burst.recentFails[0]! > FAIL_BURST_WINDOW_MS) {
    burst.recentFails.shift()
  }
  if (burst.recentFails.length >= FAIL_BURST_COUNT) {
    burst.backoffUntil = now + BACKOFF_MS
    burst.recentFails.length = 0
  }
}

/** One server's own cap, from that server's remoteness. */
function scopeMaxDials(scope: ServerScope): number {
  if (maxOverrideForTests != null) return maxOverrideForTests
  return scope.isRemote ? MAX_CONCURRENT_DIALS : MAX_CONCURRENT_DIALS_LOCAL
}

/** A place for this dial now. Every cap keeps one back from `background`
 *  dials (a cap of one can't). */
function hasRoom(scope: ServerScope, background: boolean): boolean {
  const under = (n: number, cap: number): boolean => n < (background ? Math.max(1, cap - 1) : cap)
  if (!under(stateFor(scope).inflight, scopeMaxDials(scope))) return false
  return !scope.isRemote || under(remoteInflight, MAX_CONCURRENT_REMOTE_DIALS_WINDOW)
}

function isAborted(signal?: AbortSignal): boolean {
  return signal?.aborted === true
}

/** A held handshake slot. `release` is idempotent. */
interface DialSlot {
  release: () => void
}

function takeSlot(scope: ServerScope): DialSlot {
  const key = queueKey(scope)
  const remote = scope.isRemote
  if (remote) remoteInflight += 1
  stateForKey(key).inflight += 1
  let released = false
  return {
    release: () => {
      if (released) return
      released = true
      if (remote) remoteInflight = Math.max(0, remoteInflight - 1)
      const st = stateForKey(key)
      st.inflight = Math.max(0, st.inflight - 1)
      givePlaces()
    },
  }
}

const mayDial = (scope: ServerScope, background: boolean, now = clock()): boolean =>
  gridDialBackoffRemainingMs(scope, now, background) === 0 && hasRoom(scope, background)

/** Give the free places out: what is on screen first, then the rest, each in
 *  the order they came. The place is taken here, for the waiter: between
 *  waking one and its own turn, nobody else can have it.
 *
 *  Whoever goes on waiting is woken by a place that comes free or by the timer
 *  set here. So the whole look goes by ONE reading of the clock: a backoff that
 *  ends while it lasts counts as going on, for the timer too. */
function givePlaces(): void {
  const now = clock()
  for (const background of [false, true]) {
    for (let i = 0; i < waiters.length; ) {
      const w = waiters[i]!
      if (w.background() !== background || !mayDial(w.scope, background, now)) {
        i += 1
        continue
      }
      waiters.splice(i, 1)
      w.grant(takeSlot(w.scope))
    }
  }
  // No place for something on screen: a handshake that hangs, of something that
  // isn't now, gives its own (which brings us back here).
  for (const w of waiters) {
    if (w.background() || gridDialBackoffRemainingMs(w.scope, now) > 0) continue
    const own = stateFor(w.scope).inflight >= scopeMaxDials(w.scope)
    for (const h of overdue) {
      const holds = own ? queueKey(h.scope) === queueKey(w.scope) : h.scope.isRemote && w.scope.isRemote
      if (holds && h.background() && h.drop()) return
    }
  }
  if (backoffTimer !== null) clearTimeout(backoffTimer)
  const waits = waiters.map((w) => gridDialBackoffRemainingMs(w.scope, now, w.background())).filter((ms) => ms > 0)
  // Whole milliseconds, up: a timer drops the fraction and would come early.
  backoffTimer = waiters.length > 0 ? setTimeout(givePlaces, Math.ceil(Math.min(LOOK_AGAIN_MS, ...waits))) : null
}

/** Somebody asks for it now ("Retry now"): this server's pause after failures
 *  is over, and whoever waits for it dials. */
export function dialNow(scope: ServerScope): void {
  const { shown } = stateFor(scope)
  shown.backoffUntil = 0
  shown.recentFails.length = 0
  givePlaces()
}

// Something came on screen: a dial that waited as `background` may be first
// in line now.
onDialOrder(() => {
  if (waiters.length > 0) givePlaces()
})

interface Hanging {
  scope: ServerScope
  background: IsBackground
  /** Closes it. False: it isn't connecting any more. */
  drop: () => boolean
}
/** Every handshake going on that may be given up, and those of them that take
 *  longer than HANDSHAKE_TIMEOUT_MS. */
const hanging = new Set<Hanging>()
const overdue = new Set<Hanging>()
// The network is there again: what was being made before that is dead, and what
// failed then says nothing about the server now.
onBackOnline(() => {
  for (const st of scopeStates.values()) {
    st.unanswered = { shown: 0, background: 0 }
    for (const burst of [st.shown, st.background]) {
      burst.backoffUntil = 0
      burst.recentFails.length = 0
    }
  }
  for (const h of [...hanging]) if (h.scope.isRemote) h.drop()
  givePlaces()
})

async function acquireDialSlot(scope: ServerScope, background: IsBackground, signal: AbortSignal): Promise<DialSlot> {
  if (isAborted(signal)) throw new Error('grid-dial-aborted')
  // Behind those that wait already, also when their backoff is over and they
  // haven't been told yet.
  if (waiters.length === 0 && mayDial(scope, background())) return takeSlot(scope)
  const slot = await new Promise<DialSlot | null>((resolve) => {
    const waiter: Waiter = {
      scope,
      background,
      grant: (s) => {
        signal.removeEventListener('abort', onAbort)
        resolve(s)
      },
    }
    const onAbort = (): void => {
      const i = waiters.indexOf(waiter)
      if (i >= 0) waiters.splice(i, 1)
      resolve(null)
    }
    waiters.push(waiter)
    signal.addEventListener('abort', onAbort, { once: true })
    givePlaces()
  })
  if (slot && !isAborted(signal)) return slot
  slot?.release()
  throw new Error('grid-dial-aborted')
}

/** A local grid handshake that timed out (no refusal, no error): the
 *  daemon is alive but slow. Pure, for the tests. */
export function localSlowHandshake(
  scope: Pick<ServerScope, 'isRemote'>,
  outcome: 'open' | 'failed' | 'timeout',
): boolean {
  return !scope.isRemote && outcome === 'timeout'
}

export type GridDialOpts = {
  /** Rechecked after the slot is granted, before `new WebSocket`. */
  isCancelled?: () => boolean
  /** Takes the dial back: out of the queue, or its handshake closed. */
  signal: AbortSignal
  /**
   * Runs after the slot is granted and before construct. Close the
   * prior grid socket here so N panes do not all CLOSING at once.
   */
  beforeDial?: () => void
  /** For something that isn't on screen now (a chat kept out of sight). */
  background?: IsBackground
}

/**
 * Dial a grid WS for `scope`'s server through the queue. Caller owns the
 * socket after OPEN (or after reject). Failed handshake counts toward that
 * scope's resource backoff.
 */
export async function openQueuedGridWebSocket(
  scope: ServerScope,
  url: string,
  opts: GridDialOpts,
): Promise<WebSocket> {
  const background = opts.background ?? ON_SCREEN
  const slot = await acquireDialSlot(scope, background, opts.signal)
  try {
    if (opts.isCancelled?.() || isAborted(opts.signal)) {
      throw new Error('grid-dial-aborted')
    }
    try {
      opts.beforeDial?.()
    } catch {
      /* teardown must not keep the slot */
    }
    if (opts.isCancelled?.() || isAborted(opts.signal)) {
      throw new Error('grid-dial-aborted')
    }
    let ws: WebSocket
    try {
      ws = new WebSocket(url)
    } catch {
      // WKWebView "Insufficient resources" often throws at construct.
      noteGridDialFailure(scope, clock(), background())
      throw new Error('grid-dial-failed')
    }
    ws.binaryType = 'arraybuffer'
    watchLocalSocket(scope, ws)
    // 'timeout': no answer inside HANDSHAKE_TIMEOUT_MS; 'failed': refused,
    // errored or closed before it opened.
    const outcome = await new Promise<'open' | 'failed' | 'timeout'>((resolve) => {
      const timer = setTimeout(() => {
        cleanup()
        resolve('timeout')
      }, HANDSHAKE_TIMEOUT_MS)
      const onAbort = () => {
        takenBack.add(ws)
        cleanup()
        resolve('failed')
      }
      const cleanup = () => {
        clearTimeout(timer)
        opts.signal?.removeEventListener('abort', onAbort)
        ws.onopen = null
        ws.onerror = null
        ws.onclose = null
      }
      ws.onopen = () => {
        cleanup()
        stateFor(scope).unanswered = { shown: 0, background: 0 }
        resolve('open')
      }
      ws.onerror = () => {
        cleanup()
        resolve('failed')
      }
      ws.onclose = () => {
        cleanup()
        resolve('failed')
      }
      if (isAborted(opts.signal)) {
        onAbort()
        return
      }
      opts.signal?.addEventListener('abort', onAbort)
    })
    if (opts.isCancelled?.() || isAborted(opts.signal)) {
      takenBack.add(ws)
      if (ws.readyState !== WebSocket.CLOSED) {
        try {
          ws.close()
        } catch {
          /* ignore */
        }
      }
      throw new Error('grid-dial-aborted')
    }
    if (outcome !== 'open') {
      // 0.46.18: a LOCAL handshake that only timed out is a busy daemon,
      // not a resource storm or a new token (a refusal on loopback fails
      // fast). Counting it armed the 8 s burst backoff for every local
      // socket (events and overlay too) right when the daemon came back,
      // so a 12 s stall read as 20 s offline. A remote timeout still counts.
      if (!localSlowHandshake(scope, outcome)) {
        noteGridDialFailure(scope, clock(), background())
        // Refused, errored or (remote) timed out before it opened: a stale
        // token looks exactly like this to the browser.
        if (!scope.isRemote) markLocalDaemonCredsStale()
      }
      if (ws.readyState !== WebSocket.CLOSED) {
        try {
          ws.close()
        } catch {
          /* ignore */
        }
      }
      throw new Error('grid-dial-failed')
    }
    return ws
  } finally {
    slot.release()
  }
}

/**
 * MS70: dial any other daemon socket (events, overlay, transcript,
 * chatter) through `scope`'s queue. Waits for a slot, constructs the
 * socket, and returns it right away while it is still CONNECTING; the slot
 * is released on the socket's first open / error / close. No answer after
 * UNANSWERED_MS, it is closed, and the caller's `onclose` dials again. A caller
 * that doesn't dial again says `waits`: never closed, and its slot is free after
 * HANDSHAKE_TIMEOUT_MS. A handshake that errors or closes before
 * opening counts toward this server's burst backoff, as a grid's does.
 *
 * `signal` takes the dial back until it is open: aborted while waiting it
 * throws `grid-dial-aborted`; while connecting the socket is closed. After
 * that the socket is the caller's. Throws `grid-dial-failed` when the
 * constructor throws.
 */
export async function openQueuedWebSocket(
  scope: ServerScope,
  url: string,
  opts: { signal: AbortSignal; background?: IsBackground; waits?: boolean },
): Promise<WebSocket> {
  const background = opts.background ?? ON_SCREEN
  const slot = await acquireDialSlot(scope, background, opts.signal)
  if (isAborted(opts.signal)) {
    slot.release()
    throw new Error('grid-dial-aborted')
  }
  let ws: WebSocket
  try {
    ws = new WebSocket(url)
  } catch {
    noteGridDialFailure(scope, clock(), background())
    slot.release()
    throw new Error('grid-dial-failed')
  }
  if (typeof ws.addEventListener !== 'function') {
    // A socket object without events (a test double): the slot covers
    // construction only.
    slot.release()
    return ws
  }
  watchLocalSocket(scope, ws)
  const { close } = ws
  const st = stateFor(scope)
  let settled = false
  let late = false
  const timers: ReturnType<typeof setTimeout>[] = []
  const settle = (failed: boolean): void => {
    if (settled) return
    settled = true
    timers.forEach(clearTimeout)
    overdue.delete(me)
    hanging.delete(me)
    ws.removeEventListener('open', onOpen)
    ws.removeEventListener('error', onFail)
    ws.removeEventListener('close', onFail)
    opts.signal.removeEventListener('abort', onAbort)
    ws.close = close
    if (failed) noteGridDialFailure(scope, clock(), background())
    // An error before open with no close after it (WKWebView) still means
    // the upgrade failed.
    if (failed && !scope.isRemote) markLocalDaemonCredsStale()
    slot.release()
  }
  const onOpen = (): void => {
    st.unanswered = { shown: 0, background: 0 }
    settle(false)
  }
  const onFail = (): void => settle(!late)
  const onAbort = (): void => ws.close()
  /** Closed by us: its owner hears it, and it says nothing about the server or
   *  the token. Not one that has just opened. */
  const drop = (): boolean => {
    if (settled || ws.readyState !== WebSocket.CONNECTING) return false
    ws.close()
    return true
  }
  const me: Hanging = { scope, background, drop }
  if (opts.waits) {
    timers.push(setTimeout(() => {
      late = true
      slot.release()
    }, HANDSHAKE_TIMEOUT_MS))
  } else {
    hanging.add(me)
    const nth = { ...st.unanswered }
    const limit = (n: number): number => UNANSWERED_MS[Math.min(n, UNANSWERED_MS.length - 1)]!
    const giveUp = (): void => {
      if (settled || ws.readyState !== WebSocket.CONNECTING) return
      const kind = background() ? 'background' : 'shown'
      // Lost together is once in a row.
      st.unanswered[kind] = Math.max(st.unanswered[kind], nth[kind] + 1)
      drop()
    }
    timers.push(
      setTimeout(() => {
        overdue.add(me)
        if (waiters.length > 0) givePlaces()
      }, HANDSHAKE_TIMEOUT_MS),
      setTimeout(() => {
        if (!background()) giveUp()
      }, limit(nth.shown)),
      setTimeout(giveUp, Math.max(limit(nth.shown), limit(nth.background), UNANSWERED_BACKGROUND_MS)),
    )
  }
  // Closed by its owner while it connects (quick hops through agents): that
  // says nothing about the server.
  ws.close = (...args) => {
    takenBack.add(ws)
    settle(false)
    close.apply(ws, args)
  }
  opts.signal.addEventListener('abort', onAbort, { once: true })
  ws.addEventListener('open', onOpen)
  ws.addEventListener('error', onFail)
  ws.addEventListener('close', onFail)
  return ws
}
