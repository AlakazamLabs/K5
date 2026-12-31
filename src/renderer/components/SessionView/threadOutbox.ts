// This computer's Thread sends that the server hasn't confirmed yet: the
// outbox (research-remote-thread-load-v1 Fix 3, the "sending" bubble; made
// durable by thread-send-resilience 2026-11-11, after a send typed on wake
// from sleep was lost on a remote Home room).
//
// Enter puts the message here FIRST, keyed by a `clientMsgId` (32 hex, made
// here), and saves it on this computer (IndexedDB, the Thread view cache's
// database, `threadViewCache.ts`). It shows in the Thread at once as the
// person's own bubble, at the bottom, until the server confirms it:
//
//   - "Sending…": on its way.
//   - "Waiting to send…": the server was out of reach (no answer, a time
//     out, a 5xx/408/429, the host recovering). It goes again by itself,
//     with backoff, and at once on a reconnect (the Thread's socket opening,
//     this computer's daemon coming back), on window focus and on `online`.
//   - "Not sent" with Retry / Delete: a refusal on a later try, a reused id
//     (409 `client_msg_id_reused`), or still out of reach
//     after OUTBOX_AUTO_RETRY_MAX_AGE_SEC (the daemon keeps an id ≥ 24 h;
//     past that a retry could post twice, so the person decides).
//
// The post always carries the id; a server with `post-idempotency-v1`
// (crates/k2-daemon/src/client_msg_id.rs) never posts the same id twice and
// answers a repeat with `duplicate: true` (sent). An older server ignores
// the field. A message leaves the outbox only when the server's copy shows
// (its answer, a socket frame or a catch-up read, matched by
// `doc.clientMsgId`; on an older server by text, newer than the Thread was
// at send time), or when the person deletes it. A catch-up never drops
// one: the bubbles are drawn after whatever the list holds.
//
// An entry belongs to who wrote it (`whose`). It leaves by itself only in the
// session that wrote it, or under the login with the id it was written by (a
// name can be given to somebody else). What only a name speaks for is offered
// to that name as "Not sent", and leaves when they press Retry. While somebody
// else is signed in there it stays as it is, neither shown nor sent, and holds
// up nobody's sends.
//
// Sends to one Thread go oldest first: a send made while older ones wait
// waits behind them.
//
// What is saved has no scope (a scope is a live object): an entry loaded
// after a restart waits until a view of its Thread binds one
// (`outboxBind`, from `useOverlayThread`), then goes.

import { useMemo, useSyncExternalStore } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { LOCAL_HOME_HOST, savedHostForKey } from '@/lib/host-key'
import { useConnectHostStore } from '@/stores/connect-host'
import { isWebClient } from '@/lib/is-web'
import { onDaemonConnected } from '@/lib/daemon-reconnect'
import { onHostTokenSet } from '@/lib/connect-host-hooks'
import { isNameOnly, loginOfSession, loginSaid, nameIsOf, OWNER_LOGIN, onLoginKnown, sessionOf } from '@/lib/login-id'
import { within } from '@/lib/editor/save-model/within'
import { loadWhoami } from '@/lib/shared-whoami'
import { keyMark } from '@/lib/key-mark'
import { sessionMarkOf, signedInAs, useWhoIsHere } from '@/lib/signed-in-as'
// A cycle (overlayThread imports this module): only used at call time.
import { sendOutboxEntry, type OverlayThreadItem } from './overlayThread'
import { deletePendingSend, readPendingSends, savePendingSend, type PendingSendRow } from './threadViewCache'

/** The `/boot-status` feature that takes `clientMsgId` on posts. */
export const POST_IDEMPOTENCY_FEATURE = 'post-idempotency-v1'

/** `sending`: on its way. `waiting`: out of reach, goes again by itself.
 *  `failed`: "Not sent" (Retry / Delete). */
export type OutboxState = 'sending' | 'waiting' | 'failed'

/** Saved rows of another version are ignored. */
export const OUTBOX_ROW_VERSION = 1

/** Automatic retries stop after this (the daemon keeps an id at least 24 h). */
export const OUTBOX_AUTO_RETRY_MAX_AGE_SEC = 20 * 3600

const BACKOFF_CAP_MS = 60_000
let backoffBaseMs = 2_000
let autoTimers = true

export interface OutboxEntry {
  clientMsgId: string
  /** `<hostKey>|<addr>`: the Thread it was sent to. */
  key: string
  /** The server it was written for (canonical host key). */
  hostKey: string
  /** How to reach that server now (memory only; null until a view of the
   *  Thread binds one after a restart). */
  scope: ServerScope | null
  addr: string
  /** The words as posted (the bubble's text). */
  text: string
  /** The POST body, `clientMsgId` included; every try sends it unchanged. */
  body: Record<string, unknown>
  /** The server was known to take the id at send time (else an older
   *  server's copy is matched by text too). */
  keyed: boolean
  /** Send time, unix seconds. */
  createdAtSec: number
  state: OutboxState
  error?: string
  /** Tries that failed on the way. */
  attempts: number
  /** Not before this (ms) for an automatic retry; a reconnect ignores it. */
  nextAttemptAtMs: number
  /** The login it was written under (`''` for this computer's daemon, and
   *  while a page doesn't know the name). */
  login: string
  /** The session that wrote it: a browser's by its own mark, the desktop app's
   *  by the mark of its key (lib/key-mark.ts). Absent: not known. */
  session?: string
  /** That login's id (lib/login-id.ts), once the server has said it. */
  as?: string
  /** The session that wrote it in this window (`sessionOf`): never saved. */
  from?: string
  /** The newest seq the Thread held at send time, when known: only a newer
   *  item can be an older server's copy of it. */
  afterSeq?: number
}

/** On a display item: this is an unconfirmed send. */
export interface PendingMark {
  /** Nobody can say who wrote it ({@link useUnnamedUnsent}): no words, and
   *  nothing to press. */
  unnamed?: true
  clientMsgId: string
  state: OutboxState
  error?: string
}

/** What one try of a send came to (the sender classifies the answer). */
export type OutboxSendOutcome =
  | { kind: 'sent'; item: OverlayThreadItem | null; resp?: Record<string, unknown> }
  /** Out of reach: try again. */
  | { kind: 'transient'; error: string; code?: string }
  /** Kept as "Not sent", never tried again by itself (a reused id). */
  | { kind: 'final'; error: string; code?: string }
  /** The server refused it. The first try returns the words to the
   *  message box; a later one keeps it as "Not sent". */
  | { kind: 'refused'; error: string; code?: string; addressMiss?: boolean }

const entries = new Map<string, OutboxEntry>()
const listeners = new Set<() => void>()
/** Server ids that replaced a pending bubble (drawn without the arrival
 *  animation: the bubble was already on screen). Bounded. */
const replacedIds: string[] = []
let version = 0
const inFlight = new Set<string>()
const draining = new Set<string>()
const drainAgain = new Map<string, boolean>()
let timer: ReturnType<typeof setTimeout> | null = null
let loading: Promise<void> | null = null
/** Newest seq each Thread view holds (for `afterSeq`). */
const newestSeqs = new Map<string, number>()

function changed(): void {
  version += 1
  for (const fn of [...listeners]) fn()
}

/** 32 lowercase hex characters (128 random bits). */
export function newClientMsgId(): string {
  const bytes = new Uint8Array(16)
  const c = (globalThis as { crypto?: Crypto }).crypto
  if (c?.getRandomValues) c.getRandomValues(bytes)
  else for (let i = 0; i < bytes.length; i++) bytes[i] = Math.floor(Math.random() * 256)
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('')
}

/** The Thread an entry belongs to: the server (canonical host key, so the
 *  window's own view and a Home room of the same server share it, and a
 *  re-added login keeps it) and the address. */
export function outboxKey(scope: Pick<ServerScope, 'hostKey'>, addr: string): string {
  return `${scope.hostKey}|${addr.trim()}`
}

/** Who writes a send on `scope` now (`OutboxEntry`). */
export function outboxWriter(scope: ServerScope): Pick<OutboxEntry, 'login' | 'session' | 'as' | 'from'> {
  const login = signedInAs(scope) ?? ''
  const [session, as, from] = [markOf(scope), idHere(scope), sessionOf(scope)]
  return { login, ...(session !== null ? { session } : {}), ...(as !== null ? { as } : {}), ...(from !== null ? { from } : {}) }
}

/** The id the server gave whoever is signed in there. Null: it hasn't said, or
 *  says no ids (an older one, an owner key). */
function idHere(scope: ServerScope): string | null {
  const said = scope.isRemote || isWebClient() ? loginSaid(scope) : null
  return said === null || isNameOnly(said) || said === OWNER_LOGIN ? null : said
}

type Written = Pick<OutboxEntry, 'login' | 'session' | 'as' | 'from'>

/** The session on `scope`'s server, as an entry keeps it; null on this
 *  computer's own. */
const markOf = (scope: ServerScope): string | null => (!scope.isRemote ? null : isWebClient() ? sessionMarkOf(scope) : keyMark('waiting-posts', '', scope.connectHost()?.token ?? ''))

/** The id of the login that wrote it, as far as it is known: its own session may
 *  have been named only after it was written. */
function idOf(e: Written): string | undefined {
  const later = e.from === undefined ? null : loginOfSession(e.from)
  return e.as ?? (later === null || isNameOnly(later) || later === OWNER_LOGIN ? undefined : later)
}

/** By the very session that is here now? */
function bySession(e: Written, scope: ServerScope): boolean {
  const mark = markOf(scope)
  return (mark !== null && e.session === mark) || (e.from !== undefined && e.from === sessionOf(scope))
}

/** Whose an entry is, for whoever is signed in on `scope`'s server now:
 *
 *  - `own`: written by this very session, or by the login with this id. Only
 *    these leave by themselves. (This computer's own server: always.)
 *  - `offer`: probably theirs, but only a name says so (the entry has
 *    no mark, or the server gives no ids). Shown as "Not sent": it leaves
 *    when they press Retry, never by itself.
 *  - `unnamed`: nobody can say whose. A "Not sent" without its words.
 *  - `not-now`: somebody else's, or nobody is signed in, or the server hasn't
 *    said yet who this is. Neither shown nor sent.
 */
export type Whose = 'own' | 'offer' | 'unnamed' | 'not-now'

export function whose(e: Written, scope: ServerScope): Whose {
  if (!scope.isRemote && !isWebClient()) return 'own'
  if (sessionOf(scope) === null) return 'not-now'
  if (bySession(e, scope)) return 'own'
  const as = idOf(e)
  const name = signedInAs(scope)
  // Nobody's name: a browser that didn't know it, or a server saved with a key
  // only. Nothing the server says of whoever is here can name its writer.
  const nameless = as === undefined && e.login === ''
  // No mark of that key.
  const ofAnyKey = nameless && !isWebClient() && name === '' && e.session === undefined
  if (nameless && !ofAnyKey) return 'unnamed'
  const said = loginSaid(scope)
  if (said === null) return 'not-now'
  if (as !== undefined) return said === as ? 'own' : 'not-now'
  if (ofAnyKey) return 'offer'
  // The owner's key is nobody's name; and a name can have been another login's.
  if (said === OWNER_LOGIN || name !== e.login) return 'not-now'
  return isNameOnly(said) || nameIsOf(scope.hostKey, `name:${name}`, said) ? 'offer' : 'not-now'
}
export const isOwn = (e: Written, scope: ServerScope): boolean => whose(e, scope) === 'own'

/** The server hasn't said who is signed in there. */
const notSaidYet = (scope: ServerScope): boolean => scope.isRemote && sessionOf(scope) !== null && loginSaid(scope) === null

/** How long a send waits for the server to say who is signed in. */
const ASK_MS = 10_000

/** Asks the server who is signed in there, if it hasn't said. No answer: what
 *  waits for it goes on waiting, and it is asked again with the next kick that
 *  finds the server back (a socket that opened, focus, `online`). */
export async function outboxAsk(scope: ServerScope): Promise<void> {
  if (notSaidYet(scope)) await within(loadWhoami(scope).catch(() => null), ASK_MS)
}

// An automatic renewal with the saved name and password is the same login's:
// what its session wrote goes on with the new key.
onHostTokenSet(({ hostKey, token, silent, username, prevUsername }) => {
  if (!silent || !token || isWebClient() || username !== prevUsername) return
  // The saved entry still has the key of before.
  const was = keyMark('waiting-posts', '', savedHostForKey(useConnectHostStore.getState().hosts, hostKey)?.token ?? '')
  const is = keyMark('waiting-posts', '', token)
  if (was === null || is === null) return
  const goesOn = (): void => {
    // One that has an id goes by that alone.
    for (const e of [...entries.values()]) if (e.hostKey === hostKey && idOf(e) === undefined && e.session === was) update(e.clientMsgId, { session: is })
  }
  goesOn()
  void loadOutbox().then(goesOn)
})

/** `scope` for one send of `e`: a request asks its scope for the key right
 *  before it leaves, also after waiting for a free connection and on every
 *  further try. Another login or another server is there by then: it doesn't
 *  leave. Nobody signs in on this computer's own server: that scope stays as
 *  it is. */
export function scopeForSend(e: OutboxEntry, scope: ServerScope): ServerScope {
  if (!scope.isRemote) return scope
  const creds: ServerScope['creds'] = async (how) => {
    const key = await scope.creds(how)
    const now = entries.get(e.clientMsgId) ?? e
    // The key of whoever is here at this moment, not of somebody in between.
    const same = key.token === (scope.connectHost()?.token ?? '') && (now.hostKey === undefined || now.hostKey === scope.hostKey)
    if (!same || !isOwn(now, scope)) throw new Error('Waiting to send.')
    return key
  }
  return Object.create(scope, { creds: { value: creds, enumerable: true } }) as ServerScope
}

function toRow(e: OutboxEntry): PendingSendRow {
  return {
    clientMsgId: e.clientMsgId,
    hostKey: e.hostKey,
    addr: e.addr,
    text: e.text,
    body: e.body,
    keyed: e.keyed,
    createdAtSec: e.createdAtSec,
    state: e.state,
    ...(e.error !== undefined ? { error: e.error } : {}),
    attempts: e.attempts,
    login: e.login,
    ...(e.session !== undefined ? { session: e.session } : {}),
    ...(e.as !== undefined ? { as: e.as } : {}),
    ...(e.afterSeq !== undefined ? { afterSeq: e.afterSeq } : {}),
    v: OUTBOX_ROW_VERSION,
  }
}

function fromRow(r: PendingSendRow): OutboxEntry | null {
  if (!r || r.v !== OUTBOX_ROW_VERSION) return null
  if (typeof r.clientMsgId !== 'string' || typeof r.hostKey !== 'string' || typeof r.addr !== 'string') return null
  if (typeof r.text !== 'string' || !r.body || typeof r.body !== 'object') return null
  return {
    clientMsgId: r.clientMsgId,
    key: `${r.hostKey}|${r.addr.trim()}`,
    hostKey: r.hostKey,
    scope: null,
    addr: r.addr,
    text: r.text,
    body: r.body,
    keyed: r.keyed === true,
    createdAtSec: typeof r.createdAtSec === 'number' ? r.createdAtSec : 0,
    // Whatever was on its way when this window went is unknown: try again.
    state: r.state === 'failed' ? 'failed' : 'waiting',
    ...(typeof r.error === 'string' ? { error: r.error } : {}),
    attempts: typeof r.attempts === 'number' ? r.attempts : 0,
    nextAttemptAtMs: 0,
    login: typeof r.login === 'string' ? r.login : '',
    ...(typeof r.session === 'string' ? { session: r.session } : {}),
    ...(typeof r.as === 'string' ? { as: r.as } : {}),
    ...(typeof r.afterSeq === 'number' ? { afterSeq: r.afterSeq } : {}),
  }
}

function persist(e: OutboxEntry): Promise<boolean> {
  return savePendingSend(toRow(e))
}

/** Load what this computer saved (once per window). */
export function loadOutbox(): Promise<void> {
  if (loading) return loading
  loading = (async () => {
    const rows = await readPendingSends()
    let added = false
    for (const r of rows) {
      const e = fromRow(r)
      if (!e || entries.has(e.clientMsgId)) continue
      entries.set(e.clientMsgId, e)
      added = true
    }
    if (added) changed()
  })()
  return loading
}

/** Add a send, saved on this computer. Resolves true once it is on disk. */
export function outboxAdd(entry: OutboxEntry): Promise<boolean> {
  entries.set(entry.clientMsgId, entry)
  changed()
  installTriggers()
  return persist(entry)
}

export function outboxGet(clientMsgId: string): OutboxEntry | null {
  return entries.get(clientMsgId) ?? null
}

function update(clientMsgId: string, patch: Partial<OutboxEntry>): OutboxEntry | null {
  const e = entries.get(clientMsgId)
  if (!e) return null
  const next: OutboxEntry = { ...e, ...patch }
  if ('error' in patch && patch.error === undefined) delete next.error
  entries.set(clientMsgId, next)
  changed()
  void persist(next)
  return next
}

export function outboxMark(clientMsgId: string, state: OutboxState, error?: string): void {
  update(clientMsgId, { state, error })
}

/** The server confirmed it (its answer or its copy showed). */
export function outboxSettle(clientMsgId: string, serverId?: string | null): void {
  if (serverId) {
    replacedIds.push(serverId)
    if (replacedIds.length > 100) replacedIds.splice(0, replacedIds.length - 100)
  }
  const e = entries.get(clientMsgId)
  if (!e) return
  entries.delete(clientMsgId)
  void deletePendingSend(clientMsgId)
  changed()
  // Whatever waited behind it may go now.
  if (hasQueued(e.key)) void drain(e.key, true)
}

/** Drop it (the person's Delete, or a first-try refusal whose words go
 *  back to the message box). */
export function outboxDrop(clientMsgId: string): void {
  if (!entries.delete(clientMsgId)) return
  void deletePendingSend(clientMsgId)
  changed()
}

/** Was this server id a pending bubble a moment ago? */
export function wasPendingBubble(id: string): boolean {
  return replacedIds.includes(id)
}

export function outboxEntriesFor(key: string | readonly string[]): OutboxEntry[] {
  const keys = typeof key === 'string' ? [key] : key
  return [...entries.values()].filter((e) => keys.includes(e.key))
}

/** A view of this Thread is up: entries for it go through `scope` (an
 *  entry loaded after a restart has none until now). Only for the server
 *  the scope names right now. */
export function outboxBind(scope: ServerScope, addrs: readonly string[]): void {
  const hostKey = scope.hostKey
  const keys = new Set(addrs.filter((a) => a.trim()).map((a) => `${hostKey}|${a.trim()}`))
  let any = false
  const login = signedInAs(scope)
  const id = idHere(scope)
  for (const e of entries.values()) {
    if (!keys.has(e.key)) continue
    // Written before the server had said the name or the id.
    const own = isOwn(e, scope)
    const nameIt = !!login && !e.login && own
    const idIt = id !== null && e.as === undefined && own
    if (e.scope === scope && !nameIt && !idIt) continue
    const next = { ...e, scope, ...(nameIt ? { login } : {}), ...(idIt ? { as: id } : {}) }
    entries.set(e.clientMsgId, next)
    if (nameIt || idIt) void persist(next)
    any = true
  }
  if (any) changed()
}

/** What a view of a Thread holds, newest seq (for `afterSeq`). */
export function noteThreadNewestSeq(key: string, seq: number): void {
  if (seq > 0) newestSeqs.set(key, seq)
}

export function threadNewestSeq(key: string): number | undefined {
  return newestSeqs.get(key)
}

// ── Sending ────────────────────────────────────────────────────────────────

/** What waits for one Thread from whoever is signed in there now. */
function queued(key: string): OutboxEntry[] {
  const here = [...entries.values()].filter((e) => e.key === key && e.state !== 'failed')
  const scope = here.find((e) => e.scope?.hostKey === e.hostKey)?.scope
  if (!scope) return []
  return here
    .filter((e) => isOwn(e, scope))
    .sort((a, b) => a.createdAtSec - b.createdAtSec || 0)
}

function hasQueued(key: string): boolean {
  for (const e of entries.values()) if (e.key === key && e.state !== 'failed') return true
  return false
}

/** The same writer's older unconfirmed sends to this Thread (a new one waits
 *  behind them). */
export function outboxHasEarlier(key: string, clientMsgId: string, scope: ServerScope): boolean {
  for (const e of entries.values()) {
    if (e.key !== key || e.clientMsgId === clientMsgId || e.state === 'failed') continue
    // Not said yet whose they are: they may be, and `drain` asks.
    if (isOwn(e, scope) || (notSaidYet(scope) && e.login === signedInAs(scope))) return true
  }
  return false
}

function backoffMs(attempts: number): number {
  return Math.min(BACKOFF_CAP_MS, backoffBaseMs * 2 ** Math.max(0, attempts - 1))
}

function nowSec(): number {
  return Math.floor(Date.now() / 1000)
}

/**
 * One try of one entry. `first`: the send the person just made (a refusal
 * then drops it: the words go back to the box). Null when it could not be
 * tried now (no scope, the scope names another server now, the
 * server is not saved, somebody else is signed in there, already on its way).
 */
export async function outboxAttempt(clientMsgId: string, first = false): Promise<OutboxSendOutcome | null> {
  const e = entries.get(clientMsgId)
  if (!e || !e.scope || inFlight.has(clientMsgId)) return null
  // A primary scope follows the server switcher: never post to another server.
  if (e.scope.hostKey !== e.hostKey) {
    entries.set(clientMsgId, { ...e, scope: null })
    return null
  }
  if (!isOwn(e, e.scope)) return null
  inFlight.add(clientMsgId)
  update(clientMsgId, { state: 'sending', error: undefined })
  let out: OutboxSendOutcome
  try {
    out = await sendOutboxEntry(entries.get(clientMsgId) ?? e)
  } catch (err) {
    out = { kind: 'transient', error: err instanceof Error ? err.message : String(err) }
  } finally {
    inFlight.delete(clientMsgId)
  }
  const cur = entries.get(clientMsgId)
  // Its copy showed meanwhile (a frame or a catch-up), or it was deleted.
  if (!cur) return out.kind === 'sent' || out.kind === 'transient' ? { kind: 'sent', item: null } : out
  // Somebody else signed in before it left: no try of its writer's.
  if (out.kind === 'transient' && cur.scope && !isOwn(cur, cur.scope)) {
    update(clientMsgId, { state: 'waiting', error: undefined })
    return null
  }
  switch (out.kind) {
    case 'sent':
      outboxSettle(clientMsgId, out.item?.id ?? null)
      break
    case 'transient': {
      const attempts = cur.attempts + 1
      if (nowSec() - cur.createdAtSec > OUTBOX_AUTO_RETRY_MAX_AGE_SEC) {
        update(clientMsgId, { state: 'failed', error: out.error, attempts })
      } else {
        update(clientMsgId, { state: 'waiting', error: out.error, attempts, nextAttemptAtMs: Date.now() + backoffMs(attempts) })
        scheduleTimer()
      }
      break
    }
    case 'final':
      update(clientMsgId, { state: 'failed', error: out.error })
      break
    case 'refused':
      if (first) outboxDrop(clientMsgId)
      else update(clientMsgId, { state: 'failed', error: out.error })
      break
  }
  return out
}

/** Send what waits for one Thread, oldest first; stop at the first one
 *  still out of reach (order). `force`: ignore the backoff (a reconnect). */
async function drain(key: string, force: boolean): Promise<void> {
  if (draining.has(key)) {
    drainAgain.set(key, (drainAgain.get(key) ?? false) || force)
    return
  }
  draining.add(key)
  try {
    // Something of an earlier session waits: whose it is, is known once the
    // server has said who is here. (Not with each try of another one.)
    const waits = outboxEntriesFor(key)
    const scope = waits.find((e) => e.scope?.hostKey === e.hostKey)?.scope
    if (force && scope && waits.some((e) => !bySession(e, scope))) await outboxAsk(scope)
    for (;;) {
      const next = queued(key)[0]
      if (!next || inFlight.has(next.clientMsgId) || !next.scope) break
      if (!force && next.nextAttemptAtMs > Date.now()) break
      const out = await outboxAttempt(next.clientMsgId)
      if (!out || out.kind === 'transient') break
      // It reached the server: the rest go now.
      force = true
    }
  } finally {
    draining.delete(key)
    const again = drainAgain.get(key)
    if (again !== undefined) {
      drainAgain.delete(key)
      void drain(key, again)
    } else scheduleTimer()
  }
}

/** Try what waits now: every Thread, or one server's. `force` ignores the
 *  backoff (a reconnect, focus, `online`). */
export function kickOutbox(opts: { hostKey?: string; force?: boolean } = {}): Promise<void> {
  return loadOutbox().then(async () => {
    const keys = new Set<string>()
    for (const e of entries.values()) {
      if (e.state === 'failed') continue
      if (opts.hostKey !== undefined && e.hostKey !== opts.hostKey) continue
      keys.add(e.key)
    }
    await Promise.all([...keys].map((k) => drain(k, opts.force === true)))
  })
}

/** Send one again now (the person's Retry): the same body, the SAME id. */
export async function outboxRetry(clientMsgId: string): Promise<OutboxSendOutcome | null> {
  const e = entries.get(clientMsgId)
  if (!e) return null
  // Offered: whoever presses says that it is theirs.
  const theirs = e.scope && e.scope.hostKey === e.hostKey && whose(e, e.scope) === 'offer' ? outboxWriter(e.scope) : null
  if (theirs || e.state === 'failed') update(clientMsgId, { state: 'waiting', nextAttemptAtMs: 0, ...theirs })
  const out = await outboxAttempt(clientMsgId)
  if (out && out.kind !== 'transient' && hasQueued(e.key)) void drain(e.key, true)
  return out
}

/** The next automatic try: when the first in some Thread's line may go. Only
 *  the first, as `drain` takes it: whatever stands behind it, or belongs to
 *  somebody else, says nothing about when. Set anew after every drain. */
function scheduleTimer(): void {
  if (!autoTimers) return
  let soonest = Infinity
  for (const key of new Set([...entries.values()].map((e) => e.key))) {
    const e = queued(key)[0]
    if (!e?.scope || e.scope.hostKey !== e.hostKey || !isOwn(e, e.scope) || inFlight.has(e.clientMsgId)) continue
    soonest = Math.min(soonest, e.nextAttemptAtMs)
  }
  if (timer !== null) clearTimeout(timer)
  timer = null
  if (!Number.isFinite(soonest)) return
  timer = setTimeout(() => {
    timer = null
    void kickOutbox()
  }, Math.max(0, soonest - Date.now()))
}

let triggersInstalled = false

/** Focus and `online` try what waits at once (a view's own socket reopening
 *  and this computer's daemon coming back are wired by their owners). */
function installTriggers(): void {
  if (triggersInstalled || !autoTimers || typeof window === 'undefined') return
  triggersInstalled = true
  const now = (): void => {
    void kickOutbox({ force: true })
  }
  window.addEventListener('online', now)
  window.addEventListener('focus', now)
  // This computer's daemon came back (restart, slow boot).
  onDaemonConnected(() => {
    void kickOutbox({ hostKey: LOCAL_HOME_HOST, force: true })
  })
}

// ── The view ───────────────────────────────────────────────────────────────

function subscribe(fn: () => void): () => void {
  listeners.add(fn)
  return () => {
    listeners.delete(fn)
  }
}

const getVersion = (): number => version

/** Drawn anew when the server says who is signed in there, by id or by name. */
export function useIdHere(scope: ServerScope): string | null {
  const now = (): string | null => loginSaid(scope)
  return useSyncExternalStore(onLoginKnown, now, now)
}

/** The Thread's unsent bubbles, kept current (one array per change): only
 *  those of whoever is signed in on `scope`'s server, and as "Not sent" what
 *  is offered to them (`whose`). */
export function useOutbox(keys: readonly string[], scope: ServerScope): OutboxEntry[] {
  const v = useSyncExternalStore(subscribe, getVersion, getVersion)
  const id = keys.join('\n')
  const who = useWhoIsHere(scope)
  const as = useIdHere(scope)
  // eslint-disable-next-line react-hooks/exhaustive-deps
  return useMemo(
    () =>
      outboxEntriesFor(id.split('\n')).flatMap((e): OutboxEntry[] => {
        const it = whose(e, scope)
        return it === 'own' ? [e] : it === 'offer' ? [{ ...e, state: 'failed' }] : []
      }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [id, v, scope, who, as],
  )
}

/** In the place of its words. */
export const UNNAMED_TEXT = 'A message that wasn’t sent. It may not be yours, so it isn’t shown.'

/** One "Not sent" bubble when unnamed posts wait for this Thread: they are
 *  never sent by themselves and their words are never shown, but they don't
 *  stay unsent without a sign either. Null: there are none. */
export function useUnnamedUnsent(keys: readonly string[], scope: ServerScope): OverlayThreadItem | null {
  const v = useSyncExternalStore(subscribe, getVersion, getVersion)
  const id = keys.join('\n')
  const who = useWhoIsHere(scope)
  const as = useIdHere(scope)
  return useMemo(() => {
    const e = outboxEntriesFor(id.split('\n')).find((x) => whose(x, scope) === 'unnamed')
    if (!e) return null
    const item = pendingItem({ ...e, text: UNNAMED_TEXT, state: 'failed', error: undefined })
    return { ...item, pending: { clientMsgId: e.clientMsgId, state: 'failed', unnamed: true } }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id, v, scope, who, as])
}

/** A server item is this entry's post. */
function matches(entry: OutboxEntry, item: OverlayThreadItem, baseline: ReadonlySet<string> | undefined): boolean {
  const cid = item.doc.clientMsgId
  if (cid) return cid === entry.clientMsgId
  if (entry.keyed) return false
  // No id on the server's copy (a server without the feature): a person's
  // post with the same words, newer than the Thread at send time, sent
  // around that time.
  if (entry.afterSeq !== undefined && item.seq <= entry.afterSeq) return false
  if (baseline?.has(item.id)) return false
  if (item.doc.via !== 'compose') return false
  if ((item.doc.body ?? '') !== entry.text) return false
  const at = item.doc.created_at
  return typeof at !== 'number' || Math.abs(at - entry.createdAtSec) <= 120
}

/**
 * Split `entries` against what the list holds: the ones the server's copy
 * already answers (`matched`), and the bubbles still to draw (`pending`,
 * as display items, oldest first). Each server item answers one entry.
 * `baselines` holds, per entry, the ids the list had when it first saw the
 * entry (so an older post with the same words never answers it).
 */
export function reconcileOutbox(
  outbox: readonly OutboxEntry[],
  items: readonly OverlayThreadItem[],
  baselines: ReadonlyMap<string, ReadonlySet<string>> = new Map(),
): { matched: Array<{ entry: OutboxEntry; id: string }>; pending: OverlayThreadItem[] } {
  const used = new Set<string>()
  const matched: Array<{ entry: OutboxEntry; id: string }> = []
  const pending: OverlayThreadItem[] = []
  const sorted = [...outbox].sort((a, b) => a.createdAtSec - b.createdAtSec)
  for (const e of sorted) {
    const hit = items.find((it) => !used.has(it.id) && matches(e, it, baselines.get(e.clientMsgId)))
    if (hit) {
      used.add(hit.id)
      matched.push({ entry: e, id: hit.id })
      continue
    }
    pending.push(pendingItem(e))
  }
  return { matched, pending }
}

/** The bubble for an entry: the person's own post, marked pending. */
export function pendingItem(e: OutboxEntry): OverlayThreadItem {
  const id = `pending:${e.clientMsgId}`
  return {
    collection: 'thread',
    // After everything the server has; ids keep pending ones apart.
    seq: Number.MAX_SAFE_INTEGER,
    id,
    localTime: true,
    pending: { clientMsgId: e.clientMsgId, state: e.state, ...(e.error ? { error: e.error } : {}) },
    doc: {
      id,
      kind: 'text',
      from: '',
      body: e.text,
      via: 'compose',
      created_at: e.createdAtSec,
      clientMsgId: e.clientMsgId,
    },
  }
}

/** Tests: tune the backoff and turn the timer and window triggers off. */
export function configureOutboxForTests(opts: { backoffBaseMs?: number; autoTimers?: boolean }): void {
  if (opts.backoffBaseMs !== undefined) backoffBaseMs = opts.backoffBaseMs
  if (opts.autoTimers !== undefined) autoTimers = opts.autoTimers
}

/** Tests: forget this window's outbox (`keepDisk`: a "restart", the saved
 *  rows stay; else the caller clears them with `clearPendingSendsForTests`). */
export function resetOutboxForTests(): void {
  entries.clear()
  replacedIds.length = 0
  inFlight.clear()
  draining.clear()
  drainAgain.clear()
  newestSeqs.clear()
  loading = null
  if (timer !== null) clearTimeout(timer)
  timer = null
  changed()
}
