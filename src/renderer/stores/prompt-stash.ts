// Prompt stash (spec-prompt-stash-v1, 0.46.7): the person's saved drafts on
// this device. The working copy of `lib/prompt-stash/idb.ts`.
//
// Like Home (`stores/homes.ts`), this store must NEVER subscribe to
// `onActiveHostChange`: a server switch never changes the list (acceptance
// 5). Each item remembers the server and person it was written under, for
// display only. In the web client the list is the signed-in person's on this
// server (`webPersonKey`): it empties when another login is here, and waits
// while the server hasn't named one. It runs no loop, so a headless daemon
// misses nothing; and agents never read or write it (it is the person's own
// drafts).
//
// Windows share one origin, so one IndexedDB: a change posts on a
// BroadcastChannel and the other windows read the list again.

import { create } from 'zustand'
import {
  buildStashRecord,
  expiredTombstones,
  liveNewestFirst,
  newStashId,
  oldestLive,
  STASH_CAP,
  STASH_FULL_MESSAGE,
  tombstone,
  type StashAttachment,
  type StashDraft,
  type StashFileInput,
  type StashRecord,
} from '@/lib/prompt-stash/record'
import { readAllStashRecords, readStashBlob, writeStash, type StashBlobRow, type StashWrite } from '@/lib/prompt-stash/idb'
import { movePromptsFromBefore, promptsFromBefore } from '@/lib/prompt-stash/from-before'
import { askWebPersonKey, onSignInChange, webPersonKey } from '@/lib/sign-in-here'
import { isWebClient } from '@/lib/is-web'
import { STASH_NOBODY_MESSAGE } from '@/lib/prompt-stash/failed'
import { stashDeviceId } from '@/lib/prompt-stash/device'
import { noteLocalStashChange } from '@/lib/prompt-stash/sync-runner'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'

function syncKv(): Storage | null {
  try {
    return globalThis.localStorage ?? null
  } catch {
    return null
  }
}

let localChangeListener: (() => void) | null = null

/** stash-sync-v1: the sync runner (in the window that runs it) hears
 *  about this window's saves and deletes. */
export function setStashLocalChangeListener(fn: (() => void) | null): void {
  localChangeListener = fn
}

/** A local save or delete: queue it for sync (every window shares the
 *  queue in localStorage; the runner's window also hears `storage`). The web
 *  client's (`who`) don't sync: they stay in that browser. */
function noteChanged(records: ReadonlyArray<Pick<StashRecord, 'id' | 'updated_at'>>, who: string): void {
  if (who !== '') return
  noteLocalStashChange(syncKv(), records)
  localChangeListener?.()
}

/** Device setting: remove an item once it's used. Off by default. */
export const STASH_REMOVE_AFTER_USE_KEY = 'k2.promptStash.removeAfterUse'
const CHANNEL = 'k2.prompt-stash'

export type StashSaveResult =
  | { status: 'saved'; record: StashRecord }
  /** At the cap: nothing was written. Ask, then save with `removeOldest`. */
  | { status: 'full'; oldest: StashRecord }

export interface StashSaveOptions {
  /** The person said yes to "Remove the oldest?". */
  removeOldest?: boolean
  /** Whose it is, when that was asked earlier (default: whoever is here now). */
  as?: Promise<string | null>
  /** Clock (tests). */
  now?: number
}

interface PromptStashState {
  /** Live items, newest first. */
  items: StashRecord[]
  loaded: boolean
  removeAfterUse: boolean
  /** The web client: this browser has prompts that name no login, and this
   *  person hasn't said OK to the line about them. They are never shown. */
  nobodys: boolean
  nobodysRead: () => void
  /** The web client: how many of them carry this person's name and no other
   *  (lib/prompt-stash/from-before.ts). Only the number is shown. */
  mine: number
  /** There was no room for these: they wait. */
  rest: boolean
  /** Add them to this person's list. `left`: there was no room for those. */
  addMine: () => Promise<{ added: number; left: number }>
  notMine: () => void
  load: () => Promise<void>
  save: (draft: StashDraft, files?: StashFileInput[], opts?: StashSaveOptions) => Promise<StashSaveResult>
  remove: (id: string) => Promise<void>
  /** An item was put into a composer: with "Remove after use" on, it goes. */
  markUsed: (id: string) => Promise<void>
  setRemoveAfterUse: (on: boolean) => void
}

function readRemoveAfterUse(): boolean {
  try {
    return localStorage.getItem(STASH_REMOVE_AFTER_USE_KEY) === '1'
  } catch {
    return false
  }
}

/** A Blob's bytes (FileReader where `arrayBuffer()` is missing). */
function blobBytes(b: Blob): Promise<ArrayBuffer> {
  if (typeof b.arrayBuffer === 'function') return b.arrayBuffer()
  return new Promise((resolve, reject) => {
    const r = new FileReader()
    r.onload = () => resolve(r.result as ArrayBuffer)
    r.onerror = () => reject(r.error ?? new Error('Could not read the file'))
    r.readAsArrayBuffer(b)
  })
}

/** Who said OK to the line about prompts that name no login. */
const NOBODYS_OK_KEY = 'k2.promptStash.nobodys.ok.v1'
/** Who said that those with their name aren't theirs. */
const NOT_MINE_KEY = 'k2.promptStash.notMine.v1'
function saidBy(key: string): string[] {
  try {
    const kept = JSON.parse(localStorage.getItem(key) ?? '[]') as unknown
    return Array.isArray(kept) ? (kept as string[]) : []
  } catch {
    return []
  }
}
function say(key: string): void {
  const who = webPersonKey()
  if (!who) return
  try {
    localStorage.setItem(key, JSON.stringify([...new Set([...saidBy(key), who])]))
  } catch {
    /* storage full: it is asked again */
  }
}
/** `who`: '' is the desktop app, whose list that is. */
async function fromBefore(who: string): Promise<{ nobodys: boolean; mine: number }> {
  if (who === '') return { nobodys: false, mine: 0 }
  try {
    const { any, mine } = await promptsFromBefore()
    const offered = saidBy(NOT_MINE_KEY).includes(who) ? 0 : mine.length
    return { nobodys: any && offered === 0 && !saidBy(NOBODYS_OK_KEY).includes(who), mine: offered }
  } catch (err) {
    console.warn('[stash] the list without a login wasn’t read:', err)
    return { nobodys: false, mine: 0 }
  }
}

let channel: BroadcastChannel | null = null
function getChannel(): BroadcastChannel | null {
  if (channel) return channel
  if (typeof BroadcastChannel === 'undefined') return null
  try {
    channel = new BroadcastChannel(CHANNEL)
    channel.onmessage = () => {
      void usePromptStashStore.getState().load()
    }
  } catch {
    channel = null
  }
  return channel
}
function announce(): void {
  try {
    getChannel()?.postMessage('changed')
  } catch {
    /* another window just reads it on its next load */
  }
}

// Writes run one at a time: the cap check and the write see the same list.
let queue: Promise<unknown> = Promise.resolve()
function serial<T>(fn: () => Promise<T>): Promise<T> {
  const run = queue.then(fn, fn)
  queue = run.catch(() => undefined)
  return run
}

/** The web client: whose list is in the store. */
let shownFor: string | null = null
let following = false
/** Another login here: their list, never the last one's. */
function followPerson(): void {
  if (following || !isWebClient()) return
  following = true
  onSignInChange(() => {
    const who = webPersonKey()
    if (who === shownFor) return
    shownFor = who
    usePromptStashStore.setState({ items: [], loaded: false, nobodys: false, mine: 0, rest: false })
    if (who === null) return
    void usePromptStashStore.getState().load().catch((err: unknown) => console.warn('[stash] load failed:', err))
  })
}

export const usePromptStashStore = create<PromptStashState>((set, get) => ({
  items: [],
  loaded: false,
  removeAfterUse: readRemoveAfterUse(),
  nobodys: false,
  nobodysRead: () => {
    set({ nobodys: false })
    say(NOBODYS_OK_KEY)
  },
  mine: 0,
  rest: false,
  notMine: () => {
    set({ mine: 0, rest: false, nobodys: !saidBy(NOBODYS_OK_KEY).includes(webPersonKey() ?? '') })
    say(NOT_MINE_KEY)
  },
  addMine: () => {
    const who = webPersonKey()
    return serial(async () => {
      // Asked anew: whose they are, and who is here.
      const { mine } = who ? await promptsFromBefore() : { mine: [] }
      if (!who || webPersonKey() !== who || mine.length === 0) {
        await get().load()
        return { added: 0, left: 0 }
      }
      const moved = await movePromptsFromBefore(mine, await readAllStashRecords(who), who)
      if (webPersonKey() === who) set({ rest: moved.left > 0 })
      await get().load()
      announce()
      return moved
    })
  },

  load: async () => {
    getChannel()
    followPerson()
    const who = await askWebPersonKey()
    if (who === null) return
    const all = await readAllStashRecords(who)
    if (webPersonKey() !== who) return
    shownFor = who
    set({ items: liveNewestFirst(all), loaded: true })
    const before = await fromBefore(who)
    if (webPersonKey() === who) set(before)
  },

  save: (draft, files = [], opts = {}) => {
    const whose = opts.as ?? askWebPersonKey()
    return serial(async () => {
      const who = await whose
      if (who === null) throw new Error(STASH_NOBODY_MESSAGE)
      const now = opts.now ?? Date.now()
      const all = await readAllStashRecords(who)
      const live = liveNewestFirst(all)
      let evict: StashRecord | null = null
      if (live.length >= STASH_CAP) {
        const oldest = oldestLive(all)
        if (!oldest) throw new Error('stash is full but has no oldest item')
        if (!opts.removeOldest) return { status: 'full', oldest } as const
        evict = oldest
      }
      // stash-sync-v1: each file records the device that holds it and its
      // path there; the bytes stay on this device, by attachment id.
      const deviceId = stashDeviceId()
      const attachments: StashAttachment[] = []
      const blobs: StashBlobRow[] = []
      for (const f of files) {
        const id = newStashId()
        const data = await blobBytes(f.bytes)
        attachments.push({ id, name: f.name, type: f.type, size: data.byteLength, device_id: deviceId, path: f.path ?? null })
        blobs.push({ id, type: f.type, data })
      }
      const record = buildStashRecord(draft, attachments, now, newStashId(), deviceId)
      const evicted = evict ? tombstone(evict, now, deviceId) : null
      const expired = expiredTombstones(all, now).map((r) => r.id)
      await writeStash({
        put: evicted ? [record, evicted] : [record],
        putBlobs: blobs,
        deleteRecords: expired,
        deleteBlobs: evict ? evict.attachments.map((a) => a.id) : [],
      }, who)
      noteChanged(evicted ? [record, evicted] : [record], who)
      await get().load()
      announce()
      return { status: 'saved', record } as const
    })
  },

  remove: (id) => {
    const who = webPersonKey()
    return serial(async () => {
      if (who === null) return
      const now = Date.now()
      const all = await readAllStashRecords(who)
      const rec = all.find((r) => r.id === id)
      if (!rec || rec.deleted_at !== null) return
      const t = tombstone(rec, now, stashDeviceId())
      await writeStash({ put: [t], deleteBlobs: rec.attachments.map((a) => a.id) }, who)
      noteChanged([t], who)
      await get().load()
      announce()
    })
  },

  markUsed: async (id) => {
    if (!get().removeAfterUse) return
    await get().remove(id)
  },

  setRemoveAfterUse: (on) => {
    try {
      if (on) localStorage.setItem(STASH_REMOVE_AFTER_USE_KEY, '1')
      else localStorage.removeItem(STASH_REMOVE_AFTER_USE_KEY)
    } catch {
      /* kept for this window only */
    }
    set({ removeAfterUse: on })
  },
}))

/** stash-sync-v1: merge what a pull brought, in the same queue as saves
 *  (the cap check and a merge never interleave). `fn` sees a fresh read of
 *  every record and returns the write (null: nothing to do). */
export function applyStashSync(fn: (all: StashRecord[]) => StashWrite | null): Promise<void> {
  return serial(async () => {
    const w = fn(await readAllStashRecords())
    if (!w) return
    await writeStash(w)
    await usePromptStashStore.getState().load()
    announce()
  })
}

/** An attachment's bytes as a File (to upload into a composer), or null
 *  when its bytes are gone. */
export async function readStashFile(att: StashAttachment): Promise<File | null> {
  const who = webPersonKey()
  const row = who === null ? null : await readStashBlob(att.id, who)
  if (!row) return null
  return new File([row.data], att.name, { type: row.type || att.type || 'application/octet-stream' })
}

export type StashAskResult = StashSaveResult | { status: 'cancelled' }

/** `as`: whose it is, `askWebPersonKey()` as the person presses, before
 *  anything is waited for: somebody else can be here when the rest is ready.
 *
 *  Save, and at the cap ask "Remove the oldest?" first. Never drops
 *  anything without a yes (spec "Cap: 50 stashes"). */
export async function saveToStash(
  { as, ...draft }: StashDraft & { as: Promise<string | null> },
  files: StashFileInput[] = [],
  ask: () => Promise<boolean> = askRemoveOldest,
): Promise<StashAskResult> {
  const store = usePromptStashStore.getState()
  const first = await store.save(draft, files, { as })
  if (first.status === 'saved') return first
  if (!(await ask())) return { status: 'cancelled' }
  return store.save(draft, files, { removeOldest: true, as })
}

export function askRemoveOldest(): Promise<boolean> {
  return useConfirmDialogStore.getState().confirm({
    title: 'Stash full',
    message: STASH_FULL_MESSAGE,
    confirmLabel: 'Remove oldest',
    destructive: true,
  })
}
