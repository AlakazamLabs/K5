// Prompt stash storage: IndexedDB on this device (spec-prompt-stash-v1,
// "Where it's stored"). Not localStorage: attachments would overflow it.
// In the desktop app it belongs, like Home, to the person on this computer,
// not to a server. In the web client each person of a server has a database
// of their own (`who`, `webPersonKey` in lib/sign-in-here.ts): reading, merging, forgetting and
// the cap only ever see that one.
//
// Two object stores in one database:
//   items  — the shared records (`record.ts`), keyPath `id`;
//   blobs  — attachment bytes by attachment id, never inside a record.
// Every change is one transaction over both, and a write only counts once
// the transaction completes (`oncomplete`), so the composer clears only
// after the stash is on disk.
//
// A connection the webview drops (storage pressure, a cleared site, a
// version change from another window) is opened again: `onclose` forgets
// it, and a request that finds it closing is retried once on a fresh one.
// Any other failure throws, so the caller shows it and keeps the draft.

import { coerceStashRecord, type StashRecord } from './record'

export const STASH_DB_NAME = 'k2.prompt-stash'
export const STASH_DB_VERSION = 1
const ITEMS = 'items'
const BLOBS = 'blobs'

export interface StashBlobRow {
  id: string
  type: string
  data: ArrayBuffer
}

/** One transaction's worth of changes. */
export interface StashWrite {
  put?: StashRecord[]
  putBlobs?: StashBlobRow[]
  deleteRecords?: string[]
  deleteBlobs?: string[]
}

function idb(): IDBFactory {
  const f = (globalThis as { indexedDB?: IDBFactory }).indexedDB
  if (!f) throw new Error('This window has no IndexedDB, so the stash cannot be saved.')
  return f
}

function req<T>(r: IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    r.onsuccess = () => resolve(r.result)
    r.onerror = () => reject(r.error ?? new Error('IndexedDB request failed'))
  })
}

/** The database of `who` ('': the desktop app's one). */
export const stashDbName = (who: string): string => (who ? `${STASH_DB_NAME}|${who}` : STASH_DB_NAME)

const opened = new Map<string, Promise<IDBDatabase>>()

export function openStashDb(who = ''): Promise<IDBDatabase> {
  const had = opened.get(who)
  if (had) return had
  const forget = (): void => {
    if (opened.get(who) === p) opened.delete(who)
  }
  const p = new Promise<IDBDatabase>((resolve, reject) => {
    const r = idb().open(stashDbName(who), STASH_DB_VERSION)
    r.onupgradeneeded = () => {
      const db = r.result
      if (!db.objectStoreNames.contains(ITEMS)) db.createObjectStore(ITEMS, { keyPath: 'id' })
      if (!db.objectStoreNames.contains(BLOBS)) db.createObjectStore(BLOBS, { keyPath: 'id' })
    }
    r.onsuccess = () => {
      const db = r.result
      // Another window upgrading later: let it.
      db.onversionchange = () => {
        db.close()
        forget()
      }
      // The browser closed it under us: the next use opens a new one.
      db.onclose = forget
      resolve(db)
    }
    r.onerror = () => reject(r.error ?? new Error('Could not open the stash database'))
    r.onblocked = () => reject(new Error('The stash database is held by another window'))
  })
  opened.set(who, p)
  p.catch(forget)
  return p
}

/** Close and forget the open handles (tests: a "reload"). */
export async function closeStashDbForTests(): Promise<void> {
  const all = [...opened.values()]
  opened.clear()
  for (const p of all) (await p).close()
}

/** The connection is closed or closing (`transaction()` refuses). */
function isClosedConnection(err: unknown): boolean {
  const name = (err as { name?: unknown } | null)?.name
  return name === 'InvalidStateError'
}

/** Run `fn` on the open connection; on a dropped one, open again and run
 *  it once more. */
async function withDb<T>(who: string, fn: (db: IDBDatabase) => Promise<T>): Promise<T> {
  const db = await openStashDb(who)
  try {
    return await fn(db)
  } catch (err) {
    if (!isClosedConnection(err)) throw err
    const p = opened.get(who)
    if (p && (await p.catch(() => null)) === db && opened.get(who) === p) opened.delete(who)
    return fn(await openStashDb(who))
  }
}

/** Every v1 record. A row of another version (a newer client's) is left
 *  out here and never written back (field rules: unknown `v`). */
export async function readAllStashRecords(who = ''): Promise<StashRecord[]> {
  const rows = await readRawStashRows(who)
  return rows.flatMap((row) => {
    const rec = coerceStashRecord(row)
    return rec ? [rec] : []
  })
}

/** Every row as it is stored, also one this client can't read. */
export function readRawStashRows(who = ''): Promise<unknown[]> {
  return withDb(who, (db) => req(db.transaction(ITEMS, 'readonly').objectStore(ITEMS).getAll()))
}

/** Apply `w` in one transaction; resolves once it is committed. */
export function writeStash(w: StashWrite, who = ''): Promise<void> {
  return withDb(who, (db) => writeOn(db, w))
}

async function writeOn(db: IDBDatabase, w: StashWrite): Promise<void> {
  const tx = db.transaction([ITEMS, BLOBS], 'readwrite')
  const done = new Promise<void>((resolve, reject) => {
    tx.oncomplete = () => resolve()
    tx.onerror = () => reject(tx.error ?? new Error('The stash write failed'))
    tx.onabort = () => reject(tx.error ?? new Error('The stash write was aborted'))
  })
  const items = tx.objectStore(ITEMS)
  const blobs = tx.objectStore(BLOBS)
  for (const b of w.putBlobs ?? []) blobs.put(b)
  for (const r of w.put ?? []) items.put(r)
  for (const id of w.deleteRecords ?? []) items.delete(id)
  for (const id of w.deleteBlobs ?? []) blobs.delete(id)
  await done
}

export async function readStashBlob(id: string, who = ''): Promise<StashBlobRow | null> {
  const row = (await withDb(who, (db) => req(db.transaction(BLOBS, 'readonly').objectStore(BLOBS).get(id)))) as StashBlobRow | undefined
  return row && row.data ? row : null
}

/** A row exactly as stored (tests: an unknown-`v` record stays untouched). */
export async function readRawStashRowForTests(id: string): Promise<unknown> {
  return withDb('', (db) => req(db.transaction(ITEMS, 'readonly').objectStore(ITEMS).get(id)))
}

/** Store a raw row (tests: a newer client's record). */
export async function putRawStashRowForTests(row: unknown): Promise<void> {
  await withDb(
    '',
    (db) =>
      new Promise<void>((resolve, reject) => {
        const tx = db.transaction(ITEMS, 'readwrite')
        tx.objectStore(ITEMS).put(row)
        tx.oncomplete = () => resolve()
        tx.onerror = () => reject(tx.error ?? new Error('write failed'))
      }),
  )
}
