// Unsaved words, kept on this computer (build-editors.md: drafts and the
// restore bar). Each plain file's unsaved buffer is written here as it
// changes and deleted once a save lands, so a quit, a crash or a failed save
// never takes your words with it. On open, a draft that differs from the file
// comes back ("Restored your unsaved changes from before K2 quit.").
//
//   - Whose: a server, a login on it (lib/login-id.ts) and an absolute path.
//     Never another login's. While the login isn't known a draft is kept
//     under a mark of its session, and becomes the login's once the server
//     says who it is in that session. Never an answer: offered to that same
//     session only. A page with no session of its own (only the browser's
//     cookie) gets nothing back, whatever a server says of that cookie.
//   - No id known (the server names none, or never answered): under the name
//     that signed in. Offered only when the same file is opened again, never in
//     a list. Once the server says the id, opening the file makes the draft
//     that login's, unless the server has named another id for that name
//     before: then it is somebody else's, kept and not offered. Until the
//     server has answered for this session, only what the session itself kept.
//   - One per open file: a key ends with the page (one start of a window) and
//     the open file in it (`id`), so two windows, or two columns, on one file
//     never write over or clear each other's. Everything of a file is found by
//     the front of its key.
//   - Left over: a draft nobody is typing any more. While another window's page
//     lives its drafts aren't; where that can't be told, one is offered as maybe
//     still open there. This page's own moves aside first (`left`), as the same
//     open file may write again.
//   - It isn't known who wrote it: one with no login on it (`v` 1;
//     key: server, path, perhaps more), one of a session whose login was never
//     said, one of a saved server that had only a key. On this computer's own
//     server the app is always the owner: there it is offered as any other when
//     its file is opened. On another server, in the desktop app and in a browser,
//     nobody gets it: opening the file only says that it is there
//     (`nobodysTexts`). It isn't changed or deleted, whatever its age; hiding the
//     line is for one login (`hiddenFor`).
//     What decides is the connection the app has as the owner (`DraftHome.own`),
//     never an address.
//   - **Waiting** (`waits`, `pinned`): two versions of a file, and the person
//     hasn't chosen yet (put-back.ts). It has a place of its own, by the
//     question's id: found by any window of the login, never offered as left
//     over. It goes with the answer, or with its login on that server; one of
//     a login the server never named goes with the answer only.
//   - Fields this version doesn't know stay on a row. Another one that is
//     `pinned` is never offered, moved, written over or deleted here.
//   - A new document isn't a file yet, and two windows can hold the same
//     Untitled name: its draft is under the document's own id (`doc`, its
//     viewer's, which the saved layout keeps) as well. On another computer that
//     shows the same tab there is simply no such draft.
//   - Whoever is known keeps theirs until it is saved, dropped or discarded,
//     however old and however much. When this computer takes no more, a new text
//     isn't stored and `putDraft` says so; none that is kept goes for it.
//   - Per computer: this is a view of your own unsaved words, not the
//     daemon's truth (a live doc's offline edits are the kit's).
//   - IndexedDB (never localStorage: file bodies), one small database. The
//     base the draft was typed on is kept too, so a file changed while K2
//     was closed is merged, not overwritten.
//   - Every call is wrapped: a window without IndexedDB, or a failing one,
//     keeps drafts in memory for this window only, and `putDraft` says so.
//   - Versioned by row (`v`): a row of another version is ignored. The database's
//     own version stays 1: an older app couldn't open a newer one.

import type { ServerScope } from '@/kessel/server-scope'
import { becomesId, isNameOnly, isOwnComputer, loginNow, loginSaid, loginsOf, loginSure, nameIsOf, namelessConnection, nameLoginNow, nameSaid, onLoginKnown, OWNER_LOGIN, sessionOf } from '@/lib/login-id'
import { homeHostKey } from '@/lib/host-key'
import { onSavedHostRekey } from '@/lib/connect-host-hooks'
import { randomUUID } from '@/lib/random-uuid'
import { loadWhoami } from '@/lib/shared-whoami'
import { isWebClient } from '@/lib/is-web'
import { isSecretFile } from '@/lib/secret-file'
import { webSessionMark } from '@/web/session-token'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

const DB_NAME = 'k2.editor-drafts'
const DB_VERSION = 1
const STORE = 'drafts'
export const DRAFT_VERSION = 2
/** A draft with no login on it. */
const V_NO_LOGIN = 1

export interface Draft {
  key: string
  hostKey: string
  /** Whose; null: the login wasn't known. */
  login: string | null
  /** Its session's mark, while no id is known. */
  session?: string
  /** The saved connection, when that is all that is known. */
  connection?: string
  /** The page that wrote it. */
  page?: string
  /** The open file in that page. */
  id?: string
  path: string
  /** A new document's own id; none: a file's draft. */
  doc?: string
  /** Left over: its own id. */
  left?: string
  /** Waiting for a choice: the question's id. */
  waits?: string
  /** The unsaved buffer. */
  text: string
  /** The file's text it was typed on; null when the file didn't exist. */
  base: string | null
  savedAt: number
  v: number
  /** What the base was read with: the server's mark and the file's date. */
  mark?: string | null
  date?: number | null
  /** It isn't known who wrote it: the logins that hid the line about it. */
  hiddenFor?: string[]
  /** Not to be touched by who doesn't know why. */
  pinned?: unknown
  /** Brought back, it is saved when the person says so or types on, not by itself. */
  still?: true
  /** Only in this window's memory, not in the database. */
  here?: true
}

export type DraftAt = Pick<Draft, 'mark' | 'date'>

/** Whose drafts: the server and the login at the time the file was opened. A
 *  window's scope moves on with a switch or a new sign-in; this doesn't. */
export interface DraftHome {
  readonly hostKey: string
  /** Null: not known yet. */
  login(): string | null
  /** The server named it for this session; else it is only the name that
   *  signed in, which somebody else can have had before. */
  said(): boolean
  /** The same, asking the server unless it said so already; without an answer,
   *  what the saved connection kept. Never throws. */
  ask(): Promise<string | null>
  /** The key its drafts had while the server named no id; null: none. */
  name(): string | null
  readonly session: string
  /** No session of its own: that mark is only the tab's, nobody's. */
  readonly unsigned?: boolean
  /** The open file these are the drafts of; '' where only one can be open. */
  readonly id: string
  /** A saved server without a name: its entry. */
  readonly connection: string | null
  /** This computer's own server. */
  readonly own: boolean
  /** The name signed in with there. */
  readonly oldLogin?: string
}

/** This computer's own server, in the desktop app. */
export const OWN_DRAFTS: DraftHome = { hostKey: 'local', login: () => OWNER_LOGIN, said: () => true, ask: async () => OWNER_LOGIN, name: () => null, session: '', id: '', connection: null, own: true, oldLogin: '' }

/** Session -> the mark its drafts carry until its login is known. For the page
 *  only; the web client's outlives a reload, as its session does. */
const marks = new Map<string, string>()
/** Connection -> the tab's mark there while it has no session. */
const tabMarks = new Map<string, string>()
function tabMark(connection: string): string {
  const mark = tabMarks.get(connection) ?? randomUUID()
  tabMarks.set(connection, mark)
  return mark
}

/** `id`: the open file's own, the same for all that keeps its drafts. */
export function draftHome(scope: ServerScope, id = ''): DraftHome {
  if (isOwnComputer(scope)) return id ? { ...OWN_DRAFTS, id } : OWN_DRAFTS
  const session = sessionOf(scope)
  const connection = scope.connectionKey
  const token = isWebClient() ? (scope.connectHost?.()?.token ?? '') : ''
  const mark = session === null ? tabMark(connection) : (marks.get(session) ?? webSessionMark(token) ?? randomUUID())
  if (session !== null) marks.set(session, mark)
  // Said before this page kept any draft: what an earlier page of the session kept is that login's.
  const said = loginSaid(scope)
  if (said !== null) adopt(scope.hostKey, mark, said, nameSaid(session))
  const still = (): boolean => scope.connectionKey === connection && sessionOf(scope) === session
  let login = loginNow(scope)
  let sure = loginSure(scope) !== null
  let name = nameLoginNow(scope)
  // It may have been said since, for this session.
  const now = (): string | null => {
    const later = still() ? loginSure(scope) : adopted.get(mark)
    if (later) [login, sure] = [later, true]
    else if (!sure && still()) login = loginNow(scope) ?? login
    return login
  }
  return {
    hostKey: scope.hostKey,
    session: mark,
    unsigned: session === null,
    id,
    connection: namelessConnection(scope),
    own: false,
    oldLogin: scope.connectHost?.()?.username ?? '',
    login: now,
    said: () => (now(), sure),
    name: () => (name ??= still() ? nameLoginNow(scope) : null),
    ask: async () => {
      if (session === null || !still() || loginSaid(scope) !== null) return now()
      try {
        await loadWhoami(scope)
        const said = loginSaid(scope)
        if (!still() || said === null) return now()
        ;[login, sure] = [said, true]
        adopt(scope.hostKey, mark, said, nameSaid(session))
      } catch {
        /* not known */
      }
      return login
    },
  }
}

type File = Pick<Draft, 'path' | 'doc'>
/** A file, or a new document. */
const fileOf = (d: File): string => d.path + (d.doc ? `\u0000new ${d.doc}` : '')
type Place = File & Pick<Draft, 'page' | 'id' | 'left' | 'waits'>
/** One draft of it: an open file's, or one that is left over. */
const placeOf = (d: Place): string => fileOf(d) + (d.waits !== undefined ? `\u0000waits ${d.waits}` : d.left ? `\u0000left ${d.left}` : `\u0000by ${d.page ?? ''} ${d.id ?? ''}`)
/** Whose, as the front of a key. */
const frontOf = (d: Pick<Draft, 'hostKey' | 'login' | 'session' | 'connection'>): string =>
  `${d.hostKey}\u0000${d.login !== null ? `login ${d.login}` : d.connection ? `connection ${d.connection}` : `page ${d.session}`}\u0000`
const keyOf = (d: Pick<Draft, 'hostKey' | 'login' | 'session' | 'connection'> & Place): string => frontOf(d) + placeOf(d)
/** The front of such a draft's key. */
const oldFront = (hostKey: string): string => `${hostKey}\u0000`
/** The front of every key a draft of this login's can have. */
function frontsOf(h: DraftHome): string[] {
  const { hostKey, session, connection } = h
  const [login, name] = [h.login(), h.name()]
  const fronts = [
    ...(login !== null ? [frontOf({ hostKey, login })] : []),
    ...(login !== null && name !== null && nameIsOf(hostKey, name, login) ? [frontOf({ hostKey, login: name })] : []),
    ...(connection ? [frontOf({ hostKey, login: null, connection })] : []),
    ...(h.own ? [] : [frontOf({ hostKey, login: null, session })]),
    ...(isWebClient() ? [] : [oldFront(hostKey)]),
  ]
  return [...new Set(fronts)]
}
/** Where one kept beside a pinned one at its key is. */
const besideKey = (key: string): string => `${key}\u0000beside`
/** Every key this open file's draft can have. */
const ownKeys = (h: DraftHome, at: File): string[] => frontsOf(h).flatMap((f) => [f + placeOf({ ...at, page: PAGE, id: h.id }), besideKey(f + placeOf({ ...at, page: PAGE, id: h.id }))])

/** This page, on the drafts it writes. While it lives it holds a lock of that
 *  name, so another window can tell a draft being typed from one left over. A
 *  second instance of the app on the same data doesn't see it: there a draft being
 *  typed is offered as left over, and written again with the next letter. */
let PAGE = randomUUID()
export const pageLock = (page: string): string => `k2.editor-drafts.page ${page}`
/** The page it is held or asked for. */
let lockFor: string | null = null
/** A request can fail as the page loads (it was ended and started again, say):
 *  the next one asks again. */
const LOCK_AGAIN_MS = 1_000
function holdPageLock(): void {
  const page = PAGE
  const locks = globalThis.navigator?.locks
  if (lockFor === page || !locks) return
  lockFor = page
  const again = (): void => {
    if (lockFor !== page || PAGE !== page) return
    lockFor = null
    setTimeout(() => PAGE === page && holdPageLock(), LOCK_AGAIN_MS)
  }
  try {
    // Held until the page is gone; it ends before that only by failing.
    locks.request(pageLock(page), () => new Promise(() => {})).then(again, again)
  } catch {
    again()
  }
}
/** The type of the drafts an open file passes on. */
export type DraftMore = DraftAt & Pick<Draft, 'id' | 'pinned'>

/** The open files of this page, by their own ids: what one of them keeps isn't
 *  left over, however many show the same file. */
const openHere = new Set<string>()
export function holdOpen(id: string): () => void {
  openHere.add(id)
  return () => void openHere.delete(id)
}
/** One that another open file of this page keeps. */
const typedByOther = (d: Draft, mine: string): boolean => d.page === PAGE && !!d.id && d.id !== mine && openHere.has(d.id)

/** Is somebody typing it? `left`: surely nobody, not here nor in another
 *  window; `unknown`: another window's, and no telling if that one lives. */
type Use = 'typing' | 'left' | 'unknown'
async function usesOf(rows: readonly Draft[], mine = ''): Promise<Use[]> {
  let held: Set<string | undefined> | null = null
  if (rows.some((d) => d.page && d.page !== PAGE)) {
    try {
      const q = await globalThis.navigator?.locks?.query()
      held = q ? new Set(q.held?.map((l) => l.name)) : null
    } catch {
      /* no telling */
    }
  }
  return rows.map((d) => {
    // Put aside: nobody types it any more, whichever window did that.
    if (d.left) return 'left'
    if (d.page === PAGE) return typedByOther(d, mine) ? 'typing' : 'left'
    if (!d.page) return 'left'
    return held === null ? 'unknown' : held.has(pageLock(d.page)) ? 'typing' : 'left'
  })
}

/** Only what the database doesn't have. */
const memory = new Map<string, Draft>()
let opening: Promise<IDBDatabase> | null = null

function factory(): IDBFactory | null {
  try {
    return typeof indexedDB === 'undefined' ? null : indexedDB
  } catch {
    return null
  }
}

function openDb(): Promise<IDBDatabase> | null {
  const f = factory()
  if (!f) return null
  if (opening) return opening
  const p = new Promise<IDBDatabase>((resolve, reject) => {
    let blocked = false
    const r = f.open(DB_NAME, DB_VERSION)
    r.onupgradeneeded = () => {
      if (!r.result.objectStoreNames.contains(STORE)) r.result.createObjectStore(STORE, { keyPath: 'key' })
    }
    r.onsuccess = () => {
      const db = r.result
      // It was blocked, and nobody waits for it any more.
      if (blocked) return db.close()
      // Somebody deletes or upgrades it, in another window say: let them.
      db.onversionchange = () => {
        db.close()
        if (opening === p) opening = null
      }
      // Closed by the browser: the next call opens it again, as after that.
      db.onclose = () => {
        if (opening === p) opening = null
      }
      resolve(db)
    }
    r.onerror = () => reject(r.error)
    r.onblocked = () => {
      blocked = true
      reject(new Error('editor drafts: database blocked'))
    }
  })
  opening = p
  p.catch(() => {
    if (opening === p) opening = null
  })
  return p
}

/** One transaction; resolves once it is on disk. */
function request<T>(mode: IDBTransactionMode, run: (s: IDBObjectStore) => IDBRequest<T>): Promise<T> {
  const db = openDb()
  if (!db) return Promise.reject(new Error('no database'))
  return db.then(
    (d) =>
      new Promise<T>((resolve, reject) => {
        const tx = d.transaction(STORE, mode, { durability: 'strict' })
        const req = run(tx.objectStore(STORE))
        tx.oncomplete = () => resolve(req.result)
        tx.onerror = () => reject(tx.error)
        tx.onabort = () => reject(tx.error)
      }),
  )
}

/** How often keeping drafts asks a server that hasn't said who the login is. */
const ASK_AGAIN_MS = 60_000
const askedAt = new WeakMap<DraftHome, number>()

/** Keeps `text`. True once this computer's database has it; false: only this
 *  window's memory does. */
export async function putDraft(home: DraftHome, path: string, text: string, base: string | null, doc?: string, at: DraftAt = {}): Promise<boolean> {
  return put(home, { path, ...(doc ? { doc } : {}), text, base, ...at })
}

/** Keeps a text that waits for the person's choice, under the question's id. */
export async function putWaiting(home: DraftHome, path: string, text: string, base: string | null, waits: string, at: DraftAt = {}): Promise<boolean> {
  return put(home, { path, text, base, ...at, waits, pinned: true })
}

/** Keeps the text of a tab that closed, for its writer to look at again. False:
 *  only this window's memory has it. */
export async function putClosed(home: DraftHome, path: string, text: string, base: string | null): Promise<boolean> {
  return put(home, { path, text, base, still: true, ...(isSecretFile(path) ? { here: true } : {}) })
}

async function put(home: DraftHome, what: File & DraftAt & Pick<Draft, 'text' | 'base' | 'waits' | 'pinned' | 'still' | 'here'>): Promise<boolean> {
  const login = home.login()
  const row: Omit<Draft, 'key'> = {
    hostKey: home.hostKey,
    login,
    ...(login === null || isNameOnly(login) ? { session: home.session } : {}),
    ...(login === null && home.connection ? { connection: home.connection } : {}),
    page: PAGE,
    ...(home.id ? { id: home.id } : {}),
    ...what,
    savedAt: Date.now(),
    v: DRAFT_VERSION,
  }
  holdPageLock()
  // Whose it is may be answered later; keeping it never waits for that.
  if ((login === null || isNameOnly(login)) && Date.now() - (askedAt.get(home) ?? 0) > ASK_AGAIN_MS) {
    askedAt.set(home, Date.now())
    void home.ask()
  }
  return store({ ...row, key: keyOf(row) })
}

const isPinned = (d: Draft | undefined): boolean => !!d?.pinned
/** One of `v` 1 that waits is under its key, with its login's name. */
const isWaiting = (d: Draft): boolean => d.pinned === true && (d.v === DRAFT_VERSION ? d.waits !== undefined : d.v === V_NO_LOGIN && typeof d.login === 'string')

/** Stores a row; false: only this window's memory has it. */
async function store(row: Draft): Promise<boolean> {
  memory.set(row.key, row)
  if (row.here) return false
  try {
    await request('readwrite', (s) => {
      const there = s.get(row.key) as IDBRequest<Draft | undefined>
      there.onsuccess = () => void s.put(isPinned(there.result) && (row.waits === undefined || there.result?.waits !== row.waits) ? { ...row, key: besideKey(row.key) } : row)
      return there
    })
    if (memory.get(row.key) === row) memory.delete(row.key)
    return true
  } catch {
    return false
  }
}

/** A draft put aside as left over. By the draft itself: two views that do it at
 *  once make one. */
function aside(d: Draft): Draft {
  if (d.left) return d
  const to = { ...d, left: `${d.savedAt} ${d.page ?? ''}${d.id ? ` ${d.id}` : ''}` }
  return { ...to, key: keyOf(to) }
}

/** Drafts that come to one key: the newest has it, any other text is left over. */
function meet(rows: readonly (Draft | undefined)[]): Draft[] {
  const [first, ...rest] = rows.filter((d): d is Draft => d !== undefined).sort(newest)
  const kept = first ? [first] : []
  for (const d of rest) if (!kept.some((k) => k.text === d.text)) kept.push(aside(d))
  return kept
}

/** `to` in place of `from`, beside whatever is at its key already. Nothing if
 *  `from` is gone by now: somebody dropped or moved it meanwhile. False: only
 *  this window's memory has them. */
async function rekey(from: Draft, to: Draft): Promise<boolean> {
  const inMemory = memory.has(from.key)
  const mine = [to, memory.get(to.key)]
  const kept = meet(mine)
  memory.delete(from.key)
  for (const d of kept) memory.set(d.key, d)
  if (to.here) return false
  try {
    await request('readwrite', (s) => {
      const was = s.get(from.key) as IDBRequest<Draft | undefined>
      was.onsuccess = () => {
        if ((!was.result && !inMemory) || isPinned(was.result)) return
        const there = s.get(to.key) as IDBRequest<Draft | undefined>
        there.onsuccess = () => {
          // One that waits has that key: this one stands beside it.
          if (isPinned(there.result)) s.put({ ...to, key: besideKey(to.key) })
          else for (const d of meet([...mine, there.result])) s.put(d)
          if (from.key !== to.key) s.delete(from.key)
        }
      }
      return was
    })
    for (const d of kept) if (memory.get(d.key) === d) memory.delete(d.key)
    return true
  } catch {
    return false
  }
}

/** Typed in the session `home` is of. */
const ofSession = (d: Draft, home: DraftHome): boolean => !home.unsigned && !!d.session && d.session === home.session

/** Is it this login's? By its own fields, whatever its key says. One kept
 *  under a name only is, once the server has said who has that name now. */
function isOf(d: Draft, home: DraftHome): boolean {
  if (d.hostKey !== home.hostKey) return false
  if (d.v === V_NO_LOGIN) return !isWebClient()
  const login = home.login()
  if (typeof d.login !== 'string') return d.login === null && ofSession(d, home) && (!d.connection || d.connection === home.connection)
  if (d.login === login) return home.said() || d.session === home.session
  return login !== null && d.login === home.name() && nameIsOf(home.hostKey, d.login, login)
}

const readable = (d: Draft | undefined, home: DraftHome): d is Draft =>
  !!d && isOf(d, home) && !isPinned(d) && typeof d.text === 'string' && (d.v === DRAFT_VERSION || (d.v === V_NO_LOGIN && d.login === undefined && home.own))

const newest = (a: Draft, b: Draft): number => b.savedAt - a.savedAt

/** What the database and this window's memory have under these keys. */
async function rowsAt(keys: readonly string[]): Promise<Draft[]> {
  const rows = keys.map((k) => memory.get(k))
  try {
    rows.push(...(await Promise.all(keys.map((k) => request<Draft | undefined>('readonly', (s) => s.get(k) as IDBRequest<Draft | undefined>)))))
  } catch {
    /* memory only */
  }
  return rows.filter((d): d is Draft => d !== undefined)
}

/** Everything here; per key the newest. */
async function allRows(): Promise<Draft[]> {
  let rows = [...memory.values()]
  try {
    rows = rows.concat(await request<Draft[]>('readonly', (s) => s.getAll() as IDBRequest<Draft[]>))
  } catch {
    /* memory only */
  }
  return [...new Map(rows.sort(newest).reverse().map((d) => [d.key, d])).values()]
}

/** Every draft of the file this login can have, whoever keeps it; per key the newest. */
const rowsOf = async (home: DraftHome, at: File): Promise<Draft[]> => (await under(home, at)).filter((d) => readable(d, home))

/** New documents that had this name and never became a file, whichever they were. */
const newOnesAt = async (home: DraftHome, path: string): Promise<Draft[]> => (await under(home, { path }, true)).filter((d) => readable(d, home))

/** All there is of this file under this login's fronts; per key the newest.
 *  `anyNew`: of every new document of that name instead. */
async function under(home: DraftHome, at: File, anyNew = false): Promise<Draft[]> {
  const fronts = frontsOf(home).map((f) => f + fileOf(at))
  let rows = [...memory.values()].filter((d) => fronts.some((f) => d.key === f || d.key.startsWith(`${f}\u0000`)))
  try {
    for (const f of fronts) rows = rows.concat(await request<Draft[]>('readonly', (s) => s.getAll(IDBKeyRange.bound(f, `${f}\u0000\uffff`)) as IDBRequest<Draft[]>))
  } catch {
    /* memory only */
  }
  const mine = rows.filter((d) => typeof d.text === 'string' && d.path === at.path && isOf(d, home) && (anyNew ? d.doc !== undefined : d.doc === at.doc))
  return [...new Map(mine.sort(newest).reverse().map((d) => [d.key, d])).values()]
}

/** Kept under a name while no id was known: with the id, it is that login's. */
function asKnown(d: Draft, home: DraftHome): Draft {
  const login = home.login()
  if (!isNameOnly(d.login) || login === null || isNameOnly(login)) return d
  const { session: _session, ...rest } = d
  return { ...rest, login, key: keyOf({ ...rest, login }) }
}

/** This login's newest draft of the file that isn't left over; null: none, or
 *  whose it is isn't known. */
export async function getDraft(home: DraftHome, path: string, doc?: string): Promise<Draft | null> {
  await home.ask()
  const found = (await rowsOf(home, { path, doc })).filter((d) => !d.left && !typedByOther(d, home.id)).sort(newest)[0] ?? null
  if (!found) return null
  const mine = asKnown(found, home)
  if (mine !== found) await rekey(found, mine)
  return mine
}

/** One of this login's that waits; one of `v` 1 has its login by name. */
const waitsFor = (d: Draft, home: DraftHome): boolean => isWaiting(d) && (d.v === DRAFT_VERSION || (!isWebClient() && d.login === (home.oldLogin ?? '')))

/** This login's texts of the file that wait for a choice, the newest first;
 *  `id` is the question's. */
export async function waitingOf(home: DraftHome, path: string): Promise<Draft[]> {
  await home.ask()
  return (await under(home, { path })).filter((d) => waitsFor(d, home)).sort(newest).map((d) => ({ ...d, id: d.waits ?? d.id }))
}

/** The person chose. False: the database may still have it. */
export async function dropWaiting(home: DraftHome, path: string, waits: string): Promise<boolean> {
  const mine = (await under(home, { path })).filter((d) => waitsFor(d, home) && (d.v === DRAFT_VERSION ? d.waits : (d.id ?? '')) === waits)
  return removeWaiting(mine)
}

const waitingAt = async (hostKey: string, whose: (d: Draft) => boolean): Promise<Draft[]> => (await allRows()).filter((d) => d.hostKey === hostKey && isWaiting(d) && whose(d)).sort(newest)

/** Another window may have kept one of them again since: that one stays. */
async function removeWaiting(rows: readonly Draft[]): Promise<boolean> {
  for (const d of rows) if ((memory.get(d.key)?.savedAt ?? 0) <= d.savedAt) memory.delete(d.key)
  if (rows.length === 0) return true
  try {
    await request('readwrite', (s) =>
      rows.map((d) => {
        const there = s.get(d.key) as IDBRequest<Draft | undefined>
        there.onsuccess = () => void (there.result && there.result.savedAt <= d.savedAt && s.delete(d.key))
        return there
      })[0],
    )
    return true
  } catch {
    return false
  }
}

/** Another login is used in this one's place, or the server was removed here:
 *  what waited for its choice goes, if the server named this login. Never
 *  another login's, which may share this computer, nor a text of somebody who
 *  was never named; and what was never saved stays its login's. */
export async function clearPinnedDrafts(host: ConnectHost): Promise<void> {
  if (loginSure({ hostKey: homeHostKey(host), isRemote: true, connectHost: () => host }) === null) return
  const logins = loginsOf(host)
  const whose = (d: Draft): boolean => (d.v === V_NO_LOGIN ? !!host.username && d.login === host.username : d.login !== null && logins.has(d.login))
  await removeWaiting(await waitingAt(homeHostKey(host), whose))
}

/** A login that only ran out signs in again: its entry stays, and so do its
 *  texts. An entry that gets its name is no other login. In a browser the one
 *  entry is whoever signs in next: what the one before kept waits for them. */
useConnectHostStore.subscribe((s, before) => {
  if (s.hosts === before.hosts || isWebClient()) return
  for (const was of before.hosts) {
    const now = s.hosts.find((h) => h.id === was.id)
    // Another address is no other login: its texts go along, below.
    const same = now !== undefined && (!was.username || now.username === was.username)
    if (!same) void clearPinnedDrafts(was)
  }
})

/** A saved server has another address now: its texts are found there, as what
 *  is typed in its message boxes is. Whose they are doesn't change. One whose
 *  place is taken stays where it is, and all do while another entry has the
 *  old address. Every window does it; the second finds nothing. */
async function moveServer(from: string, to: string): Promise<void> {
  const goes = (d: Draft): boolean => d.hostKey === from && (!isPinned(d) || isWaiting(d))
  const at = (d: Draft): Draft => ({ ...d, hostKey: to, key: to + d.key.slice(from.length) })
  for (const d of [...memory.values()].filter(goes)) {
    if (memory.has(at(d).key)) continue
    memory.delete(d.key)
    memory.set(at(d).key, at(d))
  }
  await request('readwrite', (s) => {
    const all = s.getAll(IDBKeyRange.bound(oldFront(from), `${oldFront(from)}\uffff`)) as IDBRequest<Draft[]>
    all.onsuccess = () => {
      for (const d of all.result.filter(goes)) {
        const there = s.get(at(d).key) as IDBRequest<Draft | undefined>
        there.onsuccess = () => {
          if (there.result) return
          s.put(at(d))
          s.delete(d.key)
        }
      }
    }
    return all
  }).catch(() => undefined) // Not done: they stay at the old address.
}
onSavedHostRekey((from, to) => {
  if (!useConnectHostStore.getState().hosts.some((h) => homeHostKey(h) === from)) void moveServer(from, to)
})

/** Text of a file that was never saved. */
export interface Leftover {
  draft: Draft
  /** False: it may still be open in another window. It is only looked at then. */
  sure: boolean
}

/** The texts of this file that were never saved and nobody is typing, the
 *  newest first. By what is known here now: no server is asked, so they are
 *  there at once. `beside`: this open file's own is being typed, and stays. */
export async function leftovers(home: DraftHome, path: string, doc?: string, beside = false): Promise<Leftover[]> {
  // A new document: also what was typed in one of that name before. Its tab is
  // gone, so nothing else would offer it.
  const own = beside ? ownKeys(home, { path, doc }) : []
  const rows = (doc === undefined ? await rowsOf(home, { path }) : await newOnesAt(home, path)).filter((d) => !own.includes(d.key))
  const uses = await usesOf(rows, home.id)
  const found = new Map<string, Leftover>()
  for (const [i, d] of rows.entries()) {
    if (uses[i] === 'typing') continue
    if (uses[i] === 'unknown') {
      found.set(d.key, { draft: d, sure: false })
      continue
    }
    const known = asKnown(d, home)
    const mine = d.page === PAGE ? aside(known) : known
    if (mine !== d) await rekey(d, mine)
    found.set(mine.key, { draft: mine, sure: true })
  }
  return [...found.values()].sort((a, b) => newest(a.draft, b.draft))
}

/** Puts what this open file keeps aside, as left over: something else is
 *  put in its place in the editor. False: the database doesn't have it there,
 *  and what is stored next would take its place. */
export async function putAside(home: DraftHome, path: string, doc?: string): Promise<boolean> {
  let all = true
  let any = false
  for (const d of await rowsAt(ownKeys(home, { path, doc }))) {
    if (isPinned(d)) continue
    any = true
    if (!(await rekey(d, aside(d)))) all = false
  }
  if (any) leftoversChanged()
  return all
}

const watchers = new Set<() => void>()
/** Called when a text of this page became a leftover, or stopped being one. */
export function onLeftovers(fn: () => void): () => void {
  watchers.add(fn)
  return () => void watchers.delete(fn)
}
export const leftoversChanged = (): void => {
  for (const fn of [...watchers]) fn()
}

/** Is it as it was? False: somebody typed on, or it is gone. */
export async function unchanged(d: Draft): Promise<boolean> {
  const now = (await rowsAt([d.key])).sort(newest)[0]
  return now !== undefined && now.savedAt === d.savedAt && now.text === d.text
}

/** Deletes a leftover. False: the database may still have it. */
export async function dropLeftover(d: Draft): Promise<boolean> {
  return remove([d.key])
}

/** One that was found is in the editor: this open file's own from now on, so a
 *  save or a discard clears it. Not stored so, it stays where it was. */
export function takeOver(home: DraftHome, d: Draft): Promise<void> {
  const work = take(home, d)
  taking.set(home, work)
  return work
}
/** A save that ends meanwhile clears the draft after it has come here, not before. */
const taking = new WeakMap<DraftHome, Promise<void>>()

async function take(home: DraftHome, was: Draft): Promise<void> {
  // It may be on its way to its login's place just now.
  if (moving.size > 0) await draftsSettled()
  const login = home.login()
  const { session: _of, connection: _at, ...told } = was
  const d = was.login === null && login !== null ? { ...told, login, key: keyOf({ ...told, login }) } : asKnown(was, home)
  if (isPinned(d)) return
  // By the file alone: one this page put aside has its own key, and moves.
  if (ownKeys(home, { path: d.path, doc: d.doc }).includes(d.key)) return
  const { key, hostKey: _host, login: _login, session: _session, connection: _connection, page: _page, id: _id, left: _left, savedAt: _at2, hiddenFor: _hidden, ...rest } = d
  if ((await put(home, rest)) || d.here) await remove([...new Set([key, was.key])])
}

/** Undo of that. False: only this window has it. */
export const bringBack = (d: Draft): Promise<boolean> => store(d)

/** The file holds `text` now: a leftover with exactly that text is saved. */
export async function fileHolds(home: DraftHome, path: string, text: string, doc?: string): Promise<void> {
  const same = (await leftovers(home, path, doc)).filter((l) => l.sure && l.draft.text === text)
  if (same.length > 0) await remove(same.map((l) => l.draft.key))
}

function unlessPinned(s: IDBObjectStore, key: string): IDBRequest<Draft | undefined> {
  const there = s.get(key) as IDBRequest<Draft | undefined>
  there.onsuccess = () => void (!isPinned(there.result) && s.delete(key))
  return there
}

async function remove(keys: readonly string[]): Promise<boolean> {
  if (keys.length === 0) return true
  for (const k of keys) memory.delete(k)
  try {
    await request('readwrite', (s) => keys.map((k) => unlessPinned(s, k))[0])
    return true
  } catch {
    return false
  }
}

/** This login's drafts on its server that nobody is typing, the newest first.
 *  None kept under a name or a connection only: that can be somebody else's. */
export async function listDrafts(home: DraftHome): Promise<Draft[]> {
  const login = await home.ask()
  if (login === null) return []
  const mine = (d: Draft): boolean => readable(d, home) && d.hostKey === home.hostKey && ((d.v === V_NO_LOGIN && home.own) || (d.v === DRAFT_VERSION && d.login !== null && d.login === login && !isNameOnly(login)))
  let rows = [...memory.values()]
  try {
    rows = rows.concat(await request<Draft[]>('readonly', (s) => s.getAll() as IDBRequest<Draft[]>))
  } catch {
    /* memory only */
  }
  const all = [...new Map(rows.filter(mine).sort(newest).reverse().map((d) => [d.key, d])).values()].sort(newest)
  const uses = await usesOf(all)
  return all.filter((_, i) => uses[i] === 'left')
}

/** Drops what this open file keeps, also under the key it had before the login
 *  was known. False: the database may still have it. */
export const clearDraft = async (home: DraftHome, path: string, doc?: string): Promise<boolean> => {
  await taking.get(home)
  return remove(ownKeys(home, { path, doc }))
}

/** A new document is a file now, at `to`, holding `saved`: what was kept of it
 *  goes there, unless the file has it. */
export async function draftBecameFile(home: DraftHome, from: string, doc: string, to: string, saved: string): Promise<void> {
  await home.ask()
  const rows = await rowsOf(home, { path: from, doc })
  const uses = await usesOf(rows)
  for (const [i, d] of rows.entries()) {
    if (d.page !== PAGE && uses[i] !== 'left') continue
    if (d.text === saved) {
      await remove([d.key])
      continue
    }
    const { doc: _doc, ...rest } = asKnown(d, home)
    // What it was typed on, if this open file typed it: what was saved.
    const own = d.page === PAGE && !d.left
    const file = { ...rest, path: to, ...(own ? { base: saved } : {}) }
    await rekey(d, { ...file, key: keyOf(file) })
  }
}

/** Mark -> the login it turned out to be. */
const adopted = new Map<string, string>()
/** Moves to a login that are on their way. */
const moving = new Set<Promise<unknown>>()
/** Once whose texts are whose is written down, as far as it was said. */
export const draftsSettled = async (): Promise<void> => void (await Promise.all(moving))

/** The page's drafts without a login are this login's, beside what it has.
 *  One transaction, so nothing reads or writes in between. */
function adopt(hostKey: string, mark: string, login: string, name: string | null): void {
  // Only a session is somebody's.
  if (![...marks.values()].includes(mark)) return
  const was = adopted.get(mark)
  // A session is one login's: what it kept never goes to a second one.
  if (was === login || (was !== undefined && !becomesId(was, login, name))) return
  /** One that was kept under another name than the server gives isn't theirs. */
  const theirs = (d: Draft): boolean => d.session === mark && d.hostKey === hostKey && (!isNameOnly(d.login) || name === null || d.login === name) && (!isPinned(d) || isWaiting(d))
  adopted.set(mark, login)
  const move = (d: Draft): Draft => {
    const { session: _session, connection: _connection, ...rest } = d
    // Still only a name: the id may come in this session.
    const to = { ...rest, login, ...(isNameOnly(login) ? { session: mark } : {}) }
    return { ...to, key: keyOf(to) }
  }
  /** One that waits, or isn't to be touched, has that key: beside it. */
  const place = (to: Draft, there: Draft | undefined): Draft => (isPinned(there) && !isWaiting(to) ? { ...to, key: besideKey(to.key) } : to)
  const moved: Draft[] = []
  for (const d of [...memory.values()].filter(theirs)) {
    const gone = move(d)
    const to = place(gone, memory.get(gone.key))
    memory.delete(d.key)
    for (const m of meet([to, memory.get(to.key)])) {
      memory.set(m.key, m)
      moved.push(m)
    }
  }
  let rows = new Map<string, Draft>()
  const work = request('readwrite', (s) => {
    const all = s.getAll() as IDBRequest<Draft[]>
    all.onsuccess = () => {
      rows = new Map(all.result.map((d) => [d.key, d]))
      for (const d of all.result) {
        if (!theirs(d)) continue
        const gone = move(d)
        if (gone.key === d.key) continue
        const to = place(gone, rows.get(gone.key))
        for (const m of meet([to, rows.get(to.key)])) {
          rows.set(m.key, m)
          s.put(m)
        }
        s.delete(d.key)
      }
    }
    return all
  }).then(async () => {
    // The database has them: this window's copies go, or one that is dropped
    // elsewhere would come back from here. What it never took is tried again.
    for (const m of moved.filter((x) => memory.get(x.key) === x)) {
      if ((rows.get(m.key)?.savedAt ?? -1) >= m.savedAt) memory.delete(m.key)
      else await store(m)
    }
  }).catch(() => {
    // Kept under its mark; the next answer tries again.
    if (adopted.get(mark) === login) adopted.delete(mark)
  })
  moving.add(work)
  void work.finally(() => moving.delete(work))
}

/** Tests: the store's own refusal, without a page before it. */
export const adoptForTests = adopt

onLoginKnown((session, login) => {
  const mark = marks.get(session)
  if (mark) adopt(session.slice(0, session.indexOf('\n')), mark, login, nameSaid(session))
})

/** Does this record, whole and as it was written, say that nobody is known? In
 *  doubt no. */
function namesNobody(d: Draft): boolean {
  if (typeof d.text !== 'string' || typeof d.path !== 'string' || typeof d.hostKey !== 'string' || (d.pinned !== undefined || d.waits !== undefined) && !(d.v === DRAFT_VERSION && isWaiting(d))) return false
  if (typeof d.key !== 'string' || !Number.isFinite(d.savedAt)) return false
  const has = (field: string): boolean => field in d
  const front =
    d.v === DRAFT_VERSION && d.login === null && typeof d.session === 'string' && d.session !== ''
      ? frontOf(d)
      : d.v === V_NO_LOGIN && !has('login') && !has('session') && !has('connection')
        ? oldFront(d.hostKey)
        : null
  return front !== null && (d.key === front + d.path || d.key.startsWith(`${front}${d.path}\u0000`))
}

/** Hidden here while the login isn't known. */
const hiddenHere = new Set<string>()
/** For whoever is here, known or not: nobody hides it for the next one. */
const hiddenKey = (home: DraftHome, key: string): string => `${home.login() ?? home.session}\u0000${key}`

/** One of them, without what is in it. */
export type NobodysText = Pick<Draft, 'key' | 'savedAt'>

/** On another server, or in a browser: the texts of this file whose writer
 *  isn't known, but for what this very session typed. Only to say that they are
 *  there, never what is in them. `holds`: the file's text; one that has the
 *  same is no news. */
export async function nobodysTexts(home: DraftHome, path: string, holds: string | null = null): Promise<NobodysText[]> {
  if (home.own) return []
  const login = home.login()
  const front = oldFront(home.hostKey)
  let found: Draft[] = []
  try {
    for (const f of [front + path, `${front}page `, `${front}connection `])
      found = found.concat(await request<Draft[]>('readonly', (s) => s.getAll(IDBKeyRange.bound(f, `${f}\uffff`)) as IDBRequest<Draft[]>))
  } catch {
    /* memory only */
  }
  found = [...new Map([...found, ...memory.values()].map((d) => [d.key, d])).values()]
  found = found.filter((d) => namesNobody(d) && d.hostKey === home.hostKey && d.path === path && d.doc === undefined && !ofSession(d, home) && d.text !== holds)
  const uses = await usesOf(found)
  return found.filter((d, i) => uses[i] === 'left' && !hiddenHere.has(hiddenKey(home, d.key)) && !(login !== null && d.hiddenFor?.includes(login)))
    .sort(newest)
    .map(({ key, savedAt }) => ({ key, savedAt }))
}

/** The line about them is hidden for this login; the texts stay as they are. */
export async function hideNobodys(home: DraftHome, texts: readonly NobodysText[]): Promise<void> {
  const login = home.login()
  for (const d of texts) {
    hiddenHere.add(hiddenKey(home, d.key))
    if (login === null) continue
    // Written again meanwhile: another text, and nothing of that is hidden.
    await request('readwrite', (s) => {
      const there = s.get(d.key) as IDBRequest<Draft | undefined>
      there.onsuccess = () =>
        void (there.result?.savedAt === d.savedAt && namesNobody(there.result) && s.put({ ...there.result, hiddenFor: [...new Set([...(there.result.hiddenFor ?? []), login])] }))
      return there
    }).catch(() => {})
  }
}

/** Tests: forget the memory copies and the open handle, as a new start does. */
export function resetDraftsForTests(): void {
  memory.clear()
  marks.clear()
  tabMarks.clear()
  adopted.clear()
  hiddenHere.clear()
  openHere.clear()
  opening = null
  lockFor = null
  PAGE = randomUUID()
}
