// The last messages of a Thread, shown at once on open
// (research-remote-thread-load-v1 Fix 4; speed pass P3b: the phone's chat
// cache model, K2 Companion `src/zen/chatCache.ts`).
//
// A VIEW cache: what this window last drew for one Thread on one server,
// kept so reopening it paints in the first frame, before any read. The
// daemon stays the truth: the hook brings the copy up to date with a delta
// (`after_seq` from the copy's newest server seq, `threadCacheMerge.ts`)
// or replaces it with the newest page, and nothing here is ever posted,
// counted as unread or marked read.
//
//   - Key: (server host key, login, Thread address). This computer's Threads
//     and other servers' alike. A login only ever gets its own copies: in a
//     browser two people may share, too (`lib/signed-in-as.ts`). Not known who
//     is signed in: nothing is read and nothing is saved.
//   - The newest 100 Thread messages per Thread (`CACHE_MAX_MESSAGES`).
//   - In memory: an LRU of 40 Threads, read synchronously (`peekThreadView`)
//     so the first frame already shows the chat.
//   - In IndexedDB on this computer (never localStorage: message bodies):
//     at most 150 Threads and 15 MB, least recently saved out first. Writes
//     go behind (coalesced per Thread) and are flushed when the window is
//     hidden. A small `meta` row per Thread (sizes, ages, cursor) is what
//     the bounds and the catch-up read, never the bodies. Several windows
//     share the database: the last write wins.
//   - Every IndexedDB call is wrapped: a window without it, or a failing
//     one, just has no saved copy.
//   - Versioned (`v`, and in the key): a row of another version is never
//     shown and is deleted when the database is opened (the server has it).
//   - A login's copies are forgotten when it signs out or is replaced, all of
//     a server's when it is removed from this computer. A page closed without
//     signing out keeps them, for that login.
//
// The same database holds this computer's unsent Thread posts (the
// `outbox` store, `threadOutbox.ts`; thread-send-resilience 2026-11-11):
// a send written here first, shown as pending from here, and deleted only
// when the server confirmed it. Its rows are NOT dropped with a server's
// view rows (a token refresh after sleep "replaces" the login), and they
// are rows of their own (the view rows are rewritten whole by every read).

import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { homeHostKey } from '@/lib/host-key'
import { isWebClient } from '@/lib/is-web'
import { nameOfSession, signedInAs } from '@/lib/signed-in-as'
import type { ServerScope } from '@/kessel/server-scope'
import { isThreadSurfaceItem, type OverlayThreadItem } from './overlayThread'
import { CACHE_MAX_MESSAGES, cacheSlice, newestSeq } from './threadCacheMerge'

/** 4: a copy belongs to a login. 3: 100 messages, `hasMore`, push-only rows marked `provisional`, local
 *  Threads too. 2: version 1 copies could hold a deleted message without
 *  its `deleted` flag (the read dropped it), painted as an empty bubble. */
export const THREAD_VIEW_CACHE_VERSION = 4
/** Messages kept per Thread. */
export const THREAD_VIEW_CACHE_ITEMS = CACHE_MAX_MESSAGES
/** Threads kept in this window's memory (the synchronous first paint). */
export const MEMORY_MAX_CHATS = 40
/** Threads kept on this computer. */
export const THREAD_VIEW_CACHE_THREADS = 150
/** Bytes kept on this computer (the JSON of the saved messages). */
export const THREAD_VIEW_CACHE_MAX_BYTES = 15 * 1024 * 1024
const DB_NAME = 'k2.thread-view-cache'
const DB_VERSION = 3
const STORE = 'threads'
/** One small row per saved Thread: what the bounds and the catch-up read. */
const META_STORE = 'meta'
/** Unsent Thread posts (`threadOutbox.ts`), keyed by `clientMsgId`. */
const OUTBOX_STORE = 'outbox'
/** Writes to IndexedDB are coalesced per Thread. */
const WRITE_DELAY_MS = 750

/** Whose copies: a login on a server. */
export interface ThreadCopiesOf {
  hostKey: string
  /** Null: not known who is signed in. Nothing is read or saved. */
  login: string | null
  /** Another server without a session here: what is kept may show (the app
   *  starts, or is offline), but nothing new is kept. */
  signedOut?: boolean
}

/** Whose copies `scope` may show and save now. */
export function copiesOf(scope: Pick<ServerScope, 'hostKey' | 'isRemote' | 'connectHost'>): ThreadCopiesOf {
  return { hostKey: scope.hostKey, login: signedInAs(scope), signedOut: scope.isRemote && !scope.connectHost()?.token }
}

export interface CachedThreadView {
  hostKey: string
  login: string
  addr: string
  conversationId: string
  items: OverlayThreadItem[]
  /** Older messages exist on the server than the newest in `items`. */
  hasMore: boolean
  savedAt: number
}

interface CacheRow extends CachedThreadView {
  key: string
  v: number
}

/** A saved Thread without its messages (`meta` store, `listThreadViews`). */
export interface ThreadViewMeta {
  key: string
  hostKey: string
  login: string
  addr: string
  conversationId: string
  savedAt: number
  /** JSON size of the saved messages. */
  bytes: number
  /** Newest server seq held (`threadCacheMerge.newestSeq`), else null. */
  cursor: number | null
  v: number
}

const memory = new Map<string, CachedThreadView>()
const pendingWrites = new Map<string, ReturnType<typeof setTimeout>>()
let watching: (() => void) | null = null
/** Goes up with every forget: a disk read begun before it brings nothing back. */
let forgets = 0

const KEY_START = `v${THREAD_VIEW_CACHE_VERSION}|`

function keyOf(hostKey: string, login: string, addr: string): string {
  return `${KEY_START}${hostKey}|${login}|${addr.trim()}`
}

function touch(key: string, view: CachedThreadView): void {
  memory.delete(key)
  memory.set(key, view)
  while (memory.size > MEMORY_MAX_CHATS) {
    const oldest = memory.keys().next().value
    if (oldest === undefined) break
    // A copy still waiting for its write keeps it (the write reads memory).
    if (pendingWrites.has(oldest)) void flushOne(oldest)
    memory.delete(oldest)
  }
}

/** The newest Thread messages, oldest first, without this window's
 *  unconfirmed send times; `truncated` when older ones were cut. */
function trimItems(items: readonly OverlayThreadItem[]): { items: OverlayThreadItem[]; truncated: boolean } {
  const thread = items.filter((it) => isThreadSurfaceItem(it))
  const sorted = [...thread].sort((a, b) => a.seq - b.seq)
  const slice = cacheSlice(sorted, THREAD_VIEW_CACHE_ITEMS)
  return {
    truncated: slice.truncated,
    items: slice.messages.map((it) => {
      if (!it.localTime) return it
      const { localTime: _local, ...rest } = it
      return rest
    }),
  }
}

// ── IndexedDB (every call wrapped) ─────────────────────────────────────────

let opening: Promise<IDBDatabase> | null = null

function idbFactory(): IDBFactory | null {
  try {
    return (globalThis as { indexedDB?: IDBFactory }).indexedDB ?? null
  } catch {
    return null
  }
}

function req<T>(r: IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    r.onsuccess = () => resolve(r.result)
    r.onerror = () => reject(r.error ?? new Error('IndexedDB request failed'))
  })
}

/** Delete the copies whose key isn't of this version ({@link KEY_START}): they
 *  can't say whose they are. The unsent posts stay. Never throws. */
async function dropOldCopies(db: IDBDatabase): Promise<void> {
  try {
    const tx = db.transaction([STORE, META_STORE], 'readwrite')
    const done = new Promise<void>((resolve, reject) => {
      tx.oncomplete = () => resolve()
      tx.onerror = () => reject(tx.error ?? new Error('delete failed'))
      tx.onabort = () => reject(tx.error ?? new Error('delete aborted'))
    })
    await Promise.all([
      ...[STORE, META_STORE].map(async (name) => {
        const store = tx.objectStore(name)
        for (const key of await req(store.getAllKeys())) if (!String(key).startsWith(KEY_START)) store.delete(key)
      }),
      done,
    ])
  } catch (e) {
    quiet('old copies', e)
  }
}

function openDb(): Promise<IDBDatabase> | null {
  const f = idbFactory()
  if (!f) return null
  if (opening) return opening
  const p = new Promise<IDBDatabase>((resolve, reject) => {
    const r = f.open(DB_NAME, DB_VERSION)
    r.onupgradeneeded = (ev) => {
      const db = r.result
      if (!db.objectStoreNames.contains(STORE)) {
        const s = db.createObjectStore(STORE, { keyPath: 'key' })
        s.createIndex('savedAt', 'savedAt')
        s.createIndex('hostKey', 'hostKey')
      } else if (ev.oldVersion < 3 && r.transaction) {
        // Rows from before the meta store: of an older version (never
        // painted) and outside the bounds. The outbox store stays.
        r.transaction.objectStore(STORE).clear()
      }
      if (!db.objectStoreNames.contains(META_STORE)) {
        db.createObjectStore(META_STORE, { keyPath: 'key' })
      }
      if (!db.objectStoreNames.contains(OUTBOX_STORE)) {
        db.createObjectStore(OUTBOX_STORE, { keyPath: 'clientMsgId' })
      }
    }
    r.onsuccess = () => {
      const db = r.result
      db.onversionchange = () => {
        db.close()
        if (opening === p) opening = null
      }
      db.onclose = () => {
        if (opening === p) opening = null
      }
      void dropOldCopies(db).then(() => resolve(db))
    }
    r.onerror = () => reject(r.error ?? new Error('Could not open the Thread view cache'))
    r.onblocked = () => reject(new Error('The Thread view cache is held by another window'))
  })
  opening = p
  p.catch(() => {
    if (opening === p) opening = null
  })
  return p
}

function quiet(what: string, err: unknown): void {
  // A window without a working IndexedDB just has no saved copy.
  console.debug(`[thread-cache] ${what}:`, err)
}

async function idbGet(key: string): Promise<CacheRow | null> {
  const open = openDb()
  if (!open) return null
  try {
    const db = await open
    const row = (await req(db.transaction(STORE, 'readonly').objectStore(STORE).get(key))) as CacheRow | undefined
    return row ?? null
  } catch (e) {
    quiet('read', e)
    return null
  }
}

function metaOf(row: CacheRow): ThreadViewMeta {
  return {
    key: row.key,
    hostKey: row.hostKey,
    login: row.login,
    addr: row.addr,
    conversationId: row.conversationId,
    savedAt: row.savedAt,
    bytes: JSON.stringify(row.items).length,
    cursor: newestSeq(row.items),
    v: row.v,
  }
}

/** Which saved Threads leave so `metas` fits the bounds (count, bytes):
 *  least recently saved first, never `keep`. Pure. */
export function evictionPlan(
  metas: readonly Pick<ThreadViewMeta, 'key' | 'savedAt' | 'bytes'>[],
  keep: string,
  maxChats = THREAD_VIEW_CACHE_THREADS,
  maxBytes = THREAD_VIEW_CACHE_MAX_BYTES,
): string[] {
  const order = [...metas].sort((a, b) => a.savedAt - b.savedAt)
  let count = order.length
  let bytes = order.reduce((n, m) => n + (m.bytes || 0), 0)
  const out: string[] = []
  for (const m of order) {
    if (count <= maxChats && bytes <= maxBytes) break
    if (m.key === keep) continue
    out.push(m.key)
    count -= 1
    bytes -= m.bytes || 0
  }
  return out
}

async function idbPut(row: CacheRow): Promise<void> {
  const open = openDb()
  if (!open) return
  try {
    const db = await open
    const tx = db.transaction([STORE, META_STORE], 'readwrite')
    const done = new Promise<void>((resolve, reject) => {
      tx.oncomplete = () => resolve()
      tx.onerror = () => reject(tx.error ?? new Error('write failed'))
      tx.onabort = () => reject(tx.error ?? new Error('write aborted'))
    })
    const store = tx.objectStore(STORE)
    const meta = tx.objectStore(META_STORE)
    store.put(row)
    meta.put(metaOf(row))
    // The bounds, from the small rows (every window's, read now).
    const metas = (await req(meta.getAll())) as ThreadViewMeta[]
    for (const key of evictionPlan(metas, row.key)) {
      store.delete(key)
      meta.delete(key)
    }
    await done
  } catch (e) {
    quiet('write', e)
  }
}

async function idbDeleteWhere(match: (row: Pick<ThreadViewMeta, 'key' | 'hostKey' | 'login' | 'addr'>) => boolean): Promise<void> {
  const open = openDb()
  if (!open) return
  try {
    const db = await open
    const tx = db.transaction([STORE, META_STORE], 'readwrite')
    const done = new Promise<void>((resolve, reject) => {
      tx.oncomplete = () => resolve()
      tx.onerror = () => reject(tx.error ?? new Error('delete failed'))
    })
    const store = tx.objectStore(STORE)
    const meta = tx.objectStore(META_STORE)
    const rows = (await req(meta.getAll())) as ThreadViewMeta[]
    for (const row of rows) {
      if (!match(row)) continue
      store.delete(row.key)
      meta.delete(row.key)
    }
    // The outbox store is never touched here (see the header).
    await done
  } catch (e) {
    quiet('delete', e)
  }
}

async function idbMetas(): Promise<ThreadViewMeta[]> {
  const open = openDb()
  if (!open) return []
  try {
    const db = await open
    const rows = (await req(db.transaction(META_STORE, 'readonly').objectStore(META_STORE).getAll())) as ThreadViewMeta[]
    return rows.filter((m) => m && m.v === THREAD_VIEW_CACHE_VERSION)
  } catch (e) {
    quiet('meta read', e)
    return []
  }
}

function coerceRow(raw: CacheRow | null, hostKey: string, login: string, addr: string): CachedThreadView | null {
  if (!raw || raw.v !== THREAD_VIEW_CACHE_VERSION) return null
  if (raw.hostKey !== hostKey || raw.login !== login || raw.addr !== addr.trim() || !Array.isArray(raw.items)) return null
  return {
    hostKey: raw.hostKey,
    login: raw.login,
    addr: raw.addr,
    conversationId: typeof raw.conversationId === 'string' ? raw.conversationId : '',
    items: raw.items,
    hasMore: raw.hasMore === true,
    savedAt: typeof raw.savedAt === 'number' ? raw.savedAt : 0,
  }
}

// ── Unsent posts (the outbox store) ────────────────────────────────────────

/** One unsent Thread post as saved on this computer (JSON only). */
export interface PendingSendRow {
  clientMsgId: string
  hostKey: string
  addr: string
  text: string
  body: Record<string, unknown>
  keyed: boolean
  createdAtSec: number
  state: string
  error?: string
  attempts: number
  /** The login it was written under (`''` for this computer). */
  login: string
  /** The web session that wrote it (`webSessionMark`). */
  session?: string
  /** That login's id (lib/login-id.ts), once the server has said it. */
  as?: string
  afterSeq?: number
  v: number
}

async function outboxTx<T>(mode: IDBTransactionMode, fn: (store: IDBObjectStore) => Promise<T> | T): Promise<T> {
  const open = openDb()
  if (!open) throw new Error('no IndexedDB')
  const db = await open
  const tx = db.transaction(OUTBOX_STORE, mode)
  const done = new Promise<void>((resolve, reject) => {
    tx.oncomplete = () => resolve()
    tx.onerror = () => reject(tx.error ?? new Error('outbox write failed'))
    tx.onabort = () => reject(tx.error ?? new Error('outbox write aborted'))
  })
  const out = await fn(tx.objectStore(OUTBOX_STORE))
  await done
  return out
}

/** Save (or replace) an unsent post. Resolves true once it is on disk,
 *  false when this window has no working IndexedDB (never throws). */
export async function savePendingSend(row: PendingSendRow): Promise<boolean> {
  try {
    await outboxTx('readwrite', (store) => {
      store.put(row)
    })
    return true
  } catch (e) {
    quiet('outbox write', e)
    return false
  }
}

/** Delete an unsent post (the server confirmed it, or the person deleted it). */
export async function deletePendingSend(clientMsgId: string): Promise<void> {
  try {
    await outboxTx('readwrite', (store) => {
      store.delete(clientMsgId)
    })
  } catch (e) {
    quiet('outbox delete', e)
  }
}

/** Every unsent post saved on this computer. */
export async function readPendingSends(): Promise<PendingSendRow[]> {
  try {
    return await outboxTx('readonly', async (store) => (await req(store.getAll())) as PendingSendRow[])
  } catch (e) {
    quiet('outbox read', e)
    return []
  }
}

// ── Sign-out / server removal ──────────────────────────────────────────────

/** The login an entry's copies are kept under; null: not known (a page that
 *  never learned the name). */
function loginOf(h: ConnectHost): string | null {
  return isWebClient() ? nameOfSession(h.token) : (h.username ?? '').trim().toLowerCase()
}

/** Forget a login's copies when it signs out or is replaced, and a server's
 *  when it leaves this computer. Installed on first use. */
function watchLogins(): void {
  watchHide()
  if (watching) return
  let before: readonly ConnectHost[] = useConnectHostStore.getState().hosts
  watching = useConnectHostStore.subscribe((s) => {
    if (s.hosts === before) return
    const old = before
    before = s.hosts
    for (const h of old) {
      if (!h.token) continue
      const key = homeHostKey(h)
      const now = s.hosts.find((x) => x.id === h.id)
      // In a browser the session says who it is: the name typed for it lands a
      // moment after it.
      const same = now?.token === h.token && (isWebClient() || now.username === h.username)
      if (now && homeHostKey(now) === key && same) continue
      // Gone with its last entry: nobody signs in there any more.
      const saved = s.hosts.some((x) => homeHostKey(x) === key)
      const login = loginOf(h)
      // Nobody knew the name: nothing was kept for it.
      if (!saved || login !== null) void forgetThreadViewsForHost(key, saved ? login : null)
    }
  })
}

// ── API ────────────────────────────────────────────────────────────────────

/** This window's copy, at once (no IndexedDB). */
export function peekThreadView(of: ThreadCopiesOf, addr: string): CachedThreadView | null {
  if (!addr.trim() || of.login === null) return null
  return memory.get(keyOf(of.hostKey, of.login, addr)) ?? null
}

/** This window's copy, else the one saved on this computer. */
export async function readThreadView(of: ThreadCopiesOf, addr: string): Promise<CachedThreadView | null> {
  watchLogins()
  if (!addr.trim() || of.login === null) return null
  const { hostKey, login } = of
  const key = keyOf(hostKey, login, addr)
  const hit = memory.get(key)
  if (hit) return hit
  const gone = forgets
  const row = coerceRow(await idbGet(key), hostKey, login, addr)
  // A save that landed meanwhile is newer than the disk copy.
  const now = memory.get(key)
  if (now) return now
  // Forgotten while the disk was read (signed out): not back into memory.
  if (gone !== forgets) return null
  if (row) touch(key, row)
  return row
}

/** Remember what the hook now holds for this Thread (the server's read and
 *  what followed it). `hasMore`: the server has older messages than these
 *  (a copy cut to the newest 100 has them either way). */
export function saveThreadView(
  of: ThreadCopiesOf,
  addr: string,
  conversationId: string,
  items: readonly OverlayThreadItem[],
  now: number = Date.now(),
  opts: { hasMore?: boolean } = {},
): void {
  if (!addr.trim() || of.login === null || of.signedOut) return
  watchLogins()
  const { hostKey, login } = of
  const key = keyOf(hostKey, login, addr)
  const trimmed = trimItems(items)
  const view: CachedThreadView = {
    hostKey,
    login,
    addr: addr.trim(),
    conversationId,
    items: trimmed.items,
    hasMore: opts.hasMore === true || trimmed.truncated,
    savedAt: now,
  }
  touch(key, view)
  const prev = pendingWrites.get(key)
  if (prev) clearTimeout(prev)
  pendingWrites.set(
    key,
    setTimeout(() => {
      void flushOne(key)
    }, WRITE_DELAY_MS),
  )
}

/** Write one Thread's pending save now (reads memory at once). */
function flushOne(key: string): Promise<void> {
  const t = pendingWrites.get(key)
  if (t) clearTimeout(t)
  pendingWrites.delete(key)
  const cur = memory.get(key)
  if (!cur) return Promise.resolve()
  return idbPut({ ...cur, key, v: THREAD_VIEW_CACHE_VERSION })
}

/** Write every pending save now (the window is going to the background). */
export function flushThreadViewWrites(): Promise<void> {
  return Promise.all([...pendingWrites.keys()].map((key) => flushOne(key))).then(() => undefined)
}

let flushOnHide = false
function watchHide(): void {
  if (flushOnHide || typeof document === 'undefined') return
  flushOnHide = true
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'hidden') void flushThreadViewWrites()
  })
  if (typeof window !== 'undefined') window.addEventListener('pagehide', () => void flushThreadViewWrites())
}

/** Forget one Thread's copy (its access went, it moved, or its cursor is
 *  too far behind to catch up). */
export function forgetThreadView(of: ThreadCopiesOf, addr: string): Promise<void> {
  if (of.login === null) return Promise.resolve()
  const key = keyOf(of.hostKey, of.login, addr)
  memory.delete(key)
  const t = pendingWrites.get(key)
  if (t) clearTimeout(t)
  pendingWrites.delete(key)
  return idbDeleteWhere((row) => row.key === key)
}

export type ListedThreadView = Pick<ThreadViewMeta, 'hostKey' | 'login' | 'addr' | 'conversationId' | 'cursor' | 'savedAt'>

/** Every Thread, of every login, saved on this computer or held in this window (no
 *  messages): what the catch-up brings up to date. Newest save first. */
export async function listThreadViews(hostKey?: string): Promise<ListedThreadView[]> {
  // From the app's start on: a sign-out counts before any Thread was opened.
  watchLogins()
  const out = new Map<string, ListedThreadView>()
  for (const m of await idbMetas()) {
    out.set(m.key, { hostKey: m.hostKey, login: m.login, addr: m.addr, conversationId: m.conversationId, cursor: m.cursor, savedAt: m.savedAt })
  }
  // This window's copies are as new as any on disk (a write may wait).
  for (const [key, v] of memory) {
    out.set(key, { hostKey: v.hostKey, login: v.login, addr: v.addr, conversationId: v.conversationId, cursor: newestSeq(v.items), savedAt: v.savedAt })
  }
  return [...out.values()].filter((m) => hostKey === undefined || m.hostKey === hostKey).sort((a, b) => b.savedAt - a.savedAt)
}

/** Forget the Threads one login has on a server (signed out, replaced), or
 *  with no `login` everybody's there (the server was removed). */
export function forgetThreadViewsForHost(hostKey: string, login: string | null = null): Promise<void> {
  forgets += 1
  const goes = (v: Pick<ThreadViewMeta, 'hostKey' | 'login'>): boolean => v.hostKey === hostKey && (login === null || v.login === login)
  for (const [key, view] of [...memory]) {
    if (!goes(view)) continue
    memory.delete(key)
    const t = pendingWrites.get(key)
    if (t) clearTimeout(t)
    pendingWrites.delete(key)
  }
  return idbDeleteWhere(goes)
}

/** Forget every Thread of every server. */
export function clearThreadViews(): Promise<void> {
  memory.clear()
  for (const t of pendingWrites.values()) clearTimeout(t)
  pendingWrites.clear()
  return idbDeleteWhere(() => true)
}

/** Tests: write pending saves now, one after another. */
export async function flushThreadViewWritesForTests(): Promise<void> {
  for (const key of [...pendingWrites.keys()]) await flushOne(key)
}

/** Tests: forget this window's copies and the open database handle (a
 *  "reload": the IndexedDB rows stay). */
export async function resetThreadViewCacheForTests(opts: { keepDisk?: boolean } = {}): Promise<void> {
  if (!opts.keepDisk) await clearThreadViews()
  memory.clear()
  for (const t of pendingWrites.values()) clearTimeout(t)
  pendingWrites.clear()
  if (watching) {
    watching()
    watching = null
  }
  const p = opening
  opening = null
  if (p) {
    try {
      ;(await p).close()
    } catch {
      /* never opened */
    }
  }
}

/** Tests: delete every saved unsent post. */
export async function clearPendingSendsForTests(): Promise<void> {
  try {
    await outboxTx('readwrite', (store) => {
      store.clear()
    })
  } catch (e) {
    quiet('outbox clear', e)
  }
}
