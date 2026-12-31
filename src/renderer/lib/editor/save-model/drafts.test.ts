// @vitest-environment jsdom
// Drafts: unsaved words kept on this computer per server and file, and what
// a restart brings back (as is, merged with a file changed meanwhile, or
// nothing when the file already has them).

import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { primaryScope } from '@/kessel/server-scope'
import { resetLoginIdsForTests } from '@/lib/login-id'
import { loadWhoami, resetSharedWhoamiForTests } from '@/lib/shared-whoami'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { bringBack, clearDraft, draftBecameFile, draftHome, dropLeftover, fileHolds, leftovers, pageLock, getDraft, listDrafts, OWN_DRAFTS, putAside, putDraft, putWaiting, resetDraftsForTests, unchanged, type Draft, type DraftHome } from './drafts'
import { restoreDraft } from './useSaveModel'

beforeEach(() => {
  globalThis.indexedDB = new IDBFactory()
  resetDraftsForTests()
})

const asked = vi.hoisted(() => vi.fn())
vi.mock('@/lib/daemon-cli', async (importOriginal) => ({ ...(await importOriginal<typeof import('@/lib/daemon-cli')>()), daemonCliGet: (...a: unknown[]) => asked(...a) }))

const FILE = '/ws/a.md'
const unreachable = new Error('Failed to fetch')
const saved = (over: Partial<ConnectHost> = {}): ConnectHost => ({ id: 'b', label: 'Box B', hostname: 'b.example.k2.dev', port: 443, secure: true, username: 'alice', token: 't1', remember: false, lastConnectedAt: null, ...over })
/** The window is signed in there. */
const on = (host: ConnectHost | 'local'): void =>
  useConnectHostStore.setState({ activeHost: host, hosts: host === 'local' ? [] : [host] } as never)
/** Nothing can be written. */
const fullDisk = () =>
  vi.spyOn(IDBObjectStore.prototype, 'put').mockImplementation(function (this: IDBObjectStore) {
    const r = this.getAll()
    this.transaction.abort()
    return r as never
  })
const here = (): DraftHome => draftHome(primaryScope())
const settle = (ms = 20): Promise<void> => new Promise((r) => setTimeout(r, ms))
/** The app quits and starts again: only the database and the saved connections are left. */
const restart = (): void => {
  resetDraftsForTests()
  resetLoginIdsForTests()
  resetSharedWhoamiForTests()
}
const rows = (): Promise<Draft[]> =>
  new Promise((resolve, reject) => {
    const open = indexedDB.open('k2.editor-drafts')
    open.onerror = () => reject(open.error)
    open.onsuccess = () => {
      const r = open.result.transaction('drafts').objectStore('drafts').getAll()
      r.onsuccess = () => (open.result.close(), resolve(r.result as Draft[]))
    }
  })

beforeEach(() => {
  // An engine with locks, and no other window.
  vi.stubGlobal('navigator', { locks: { request: () => new Promise(() => {}), query: async () => ({ held: [] }) } })
  localStorage.clear()
  restart()
  on('local')
  asked.mockReset()
  asked.mockRejectedValue(unreachable)
})
afterEach(() => vi.unstubAllGlobals())

describe('drafts', () => {
  it('put, get and clear, per file', async () => {
    await putDraft(OWN_DRAFTS, FILE, 'mine', 'disk')
    expect(await getDraft(OWN_DRAFTS, FILE)).toMatchObject({ text: 'mine', base: 'disk', path: FILE, hostKey: 'local' })
    expect(await getDraft(OWN_DRAFTS, '/ws/b.md')).toBeNull()
    expect(await clearDraft(OWN_DRAFTS, FILE)).toBe(true)
    expect(await getDraft(OWN_DRAFTS, FILE)).toBeNull()
  })

  it('guard: says whether the database has it, once it does', async () => {
    expect(await putDraft(OWN_DRAFTS, FILE, 'kept', 'disk')).toBe(true)
    restart()
    expect((await getDraft(OWN_DRAFTS, FILE))?.text).toBe('kept')
  })

  it('guard: a write the database gives up says no; this window still has the text', async () => {
    const put = vi.spyOn(IDBObjectStore.prototype, 'put').mockImplementation(function (this: IDBObjectStore) {
      const r = this.getAll()
      this.transaction.abort()
      return r as never
    })
    expect(await putDraft(OWN_DRAFTS, FILE, 'memory', null)).toBe(false)
    put.mockRestore()
    expect((await getDraft(OWN_DRAFTS, FILE))?.text).toBe('memory')
  })

  it('guard: without a database: no, and this window still has the text', async () => {
    vi.stubGlobal('indexedDB', undefined)
    restart()
    expect(await putDraft(OWN_DRAFTS, FILE, 'memory', null)).toBe(false)
    expect((await getDraft(OWN_DRAFTS, FILE))?.text).toBe('memory')
  })

  it('guard: however old, it is still there', async () => {
    const spy = vi.spyOn(Date, 'now').mockReturnValue(1000)
    await putDraft(OWN_DRAFTS, FILE, 'old', 'disk')
    spy.mockRestore()
    expect((await getDraft(OWN_DRAFTS, FILE))?.text).toBe('old')
    expect((await listDrafts(OWN_DRAFTS)).map((d) => d.savedAt)).toEqual([1000])
  })

  it('guard: the list: one per file, the newest first, and only this server’s', async () => {
    let at = 1000
    const spy = vi.spyOn(Date, 'now').mockImplementation(() => at++)
    await putDraft(OWN_DRAFTS, '/ws/a.md', 'a1', null)
    await putDraft(OWN_DRAFTS, '/ws/b.md', 'b', null)
    await putDraft(OWN_DRAFTS, '/ws/a.md', 'a2', null)
    spy.mockRestore()
    asked.mockResolvedValue({ id: 'u-1' })
    on(saved())
    await putDraft(here(), '/ws/c.md', 'c', null)
    expect((await listDrafts(OWN_DRAFTS)).map((d) => d.text)).toEqual(['a2', 'b'])
    expect((await listDrafts(here())).map((d) => d.text)).toEqual(['c'])
  })
})

describe('new documents of one name', () => {
  const NEW = '/ws/Untitled.md'

  it('guard: text of one whose tab is gone is offered in the next one, by its own id; a file of that name never gets it', async () => {
    await putDraft(OWN_DRAFTS, NEW, 'typed before', null, 'doc-1')
    restart()
    expect((await leftovers(OWN_DRAFTS, NEW, 'doc-2')).map((l) => [l.draft.text, l.draft.doc])).toEqual([['typed before', 'doc-1']])
    expect(await leftovers(OWN_DRAFTS, NEW)).toEqual([])
    expect(await getDraft(OWN_DRAFTS, NEW, 'doc-2')).toBeNull()
  })
})

describe('how much is kept', () => {
  const big = 'x'.repeat(6_000_000)
  const paths = async (): Promise<string[]> => [...new Set((await rows()).map((d) => d.path))].sort()

  it('a new text never takes the place of an older one, however much there is', async () => {
    for (const n of [1, 2, 3, 4, 5]) await putDraft({ ...OWN_DRAFTS, id: `${n}` }, `/ws/${n}.md`, big, null)
    restart()
    await putDraft({ ...OWN_DRAFTS, id: '6' }, '/ws/6.md', big, null)
    expect(await paths()).toEqual([1, 2, 3, 4, 5, 6].map((n) => `/ws/${n}.md`))
  }, 30_000)

  it('guard: this computer takes no more: the new one says so, the older ones stay', async () => {
    for (const n of [1, 2]) await putDraft({ ...OWN_DRAFTS, id: `${n}` }, `/ws/${n}.md`, 'older', null)
    const full = fullDisk()
    expect(await putDraft({ ...OWN_DRAFTS, id: '3' }, '/ws/3.md', 'new', null)).toBe(false)
    full.mockRestore()
    expect(await paths()).toEqual(['/ws/1.md', '/ws/2.md'])
  })

  it('guard: put aside where one waits already: both stay', async () => {
    await putDraft({ ...OWN_DRAFTS, id: 'a' }, FILE, 'mine', null)
    const [mine] = await rows()
    const at = `${mine.savedAt} ${mine.page} a`
    const db = await new Promise<IDBDatabase>((r) => {
      const open = indexedDB.open('k2.editor-drafts')
      open.onsuccess = () => r(open.result)
    })
    db.transaction('drafts', 'readwrite').objectStore('drafts').put({ ...mine, key: mine.key.replace(/\u0000by .*$/, `\u0000left ${at}`), text: 'somebody’s', pinned: 'yes' })
    await settle()
    db.close()
    expect(await putAside({ ...OWN_DRAFTS, id: 'a' }, FILE)).toBe(true)
    // What the open file keeps next has its place.
    await putDraft({ ...OWN_DRAFTS, id: 'a' }, FILE, 'typed next', null)
    restart()
    expect((await leftovers(OWN_DRAFTS, FILE)).map((l) => l.draft.text).sort()).toEqual(['mine', 'typed next'])
    expect((await rows()).map((d) => d.text).sort()).toEqual(['mine', 'somebody’s', 'typed next'])
  })

  it('guard: one another window put aside is left over, also while that window lives', async () => {
    await putDraft({ ...OWN_DRAFTS, id: '/ws/1.md' }, '/ws/1.md', 'mine', null)
    await putAside({ ...OWN_DRAFTS, id: '/ws/1.md' }, '/ws/1.md')
    const page = (await rows())[0].page!
    restart()
    vi.stubGlobal('navigator', { locks: { request: () => new Promise(() => {}), query: async () => ({ held: [{ name: pageLock(page) }] }) } })
    expect((await leftovers(OWN_DRAFTS, '/ws/1.md')).map((l) => l.sure)).toEqual([true])
  })
})

describe('somebody else needs the database', () => {
  /** Done, or `null`: it still waits for this window. */
  const within = (r: IDBOpenDBRequest): Promise<string | null> =>
    new Promise((resolve) => {
      const t = setTimeout(() => resolve(null), 1_000)
      r.onsuccess = () => {
        clearTimeout(t)
        if (r.result) r.result.close()
        resolve('done')
      }
    })

  it('guard: it can be deleted while this window has it open; what is typed next is stored again', async () => {
    await putDraft(OWN_DRAFTS, FILE, 'typed', 'disk')
    expect(await within(indexedDB.deleteDatabase('k2.editor-drafts'))).toBe('done')
    expect(await putDraft(OWN_DRAFTS, FILE, 'typed on', 'disk')).toBe(true)
    expect((await rows()).map((d) => d.text)).toEqual(['typed on'])
  })

  it('guard: a later version can upgrade it while this window has it open; this one then says that it can’t store, and still has the text', async () => {
    await putDraft(OWN_DRAFTS, FILE, 'typed', 'disk')
    expect(await within(indexedDB.open('k2.editor-drafts', 2))).toBe('done')
    expect(await putDraft(OWN_DRAFTS, FILE, 'typed on', 'disk')).toBe(false)
    expect((await getDraft(OWN_DRAFTS, FILE))?.text).toBe('typed on')
    expect((await rows()).map((d) => d.text)).toEqual(['typed'])
  })
})

/** Rows as something else wrote them. */
const write = (...all: object[]): Promise<void> =>
  new Promise((resolve, reject) => {
    const open = indexedDB.open('k2.editor-drafts', 1)
    open.onupgradeneeded = () => void open.result.createObjectStore('drafts', { keyPath: 'key' })
    open.onerror = () => reject(open.error)
    open.onsuccess = () => {
      const tx = open.result.transaction('drafts', 'readwrite')
      for (const r of all) tx.objectStore('drafts').put(r)
      tx.oncomplete = () => (open.result.close(), resolve())
    }
  })

describe('one draft per open file', () => {
  it('guard: two columns on one file: neither writes over nor clears the other’s', async () => {
    const [a, b] = [draftHome(primaryScope(), 'pane-a'), draftHome(primaryScope(), 'pane-b')]
    await putDraft(a, FILE, 'a', 'disk')
    await putDraft(b, FILE, 'b', 'disk')
    expect((await rows()).map((d) => d.text).sort()).toEqual(['a', 'b'])
    await clearDraft(a, FILE)
    expect((await rows()).map((d) => d.text)).toEqual(['b'])
  })

  it('guard: the same open file in two windows, as a kept layout has it: one each', async () => {
    const home = (): DraftHome => draftHome(primaryScope(), 'pane-a')
    await putDraft(home(), FILE, 'there', 'disk')
    restart()
    await putDraft(home(), FILE, 'here', 'disk')
    await clearDraft(home(), FILE)
    expect((await rows()).map((d) => d.text)).toEqual(['there'])
  })

  it('guard: discarding also drops what the same open file kept before its login was known', async () => {
    on(saved())
    const home = draftHome(primaryScope(), 'pane-a')
    await putDraft(home, FILE, 'mine', 'disk')
    const early = (await rows())[0]
    asked.mockResolvedValue({ username: 'alice', id: 'u-1' })
    await loadWhoami(primaryScope())
    await settle()
    // A write that was still under way comes in late, under the old key.
    await write(early)
    await putDraft(home, FILE, 'mine more', 'disk')
    expect(await rows()).toHaveLength(2)
    await clearDraft(home, FILE)
    expect(await rows()).toEqual([])
  })
})

describe('what this version doesn’t write', () => {
  const row = (over: object): object => ({ hostKey: 'local', login: 'owner', path: FILE, page: 'p', text: 'theirs', base: 'disk', savedAt: 5, v: 2, key: `local\0login owner\0${FILE}\0by p pane-a`, ...over })

  it('guard: what the base was read with stays on a row, also when it moves', async () => {
    on(saved())
    await write({ ...row({ hostKey: here().hostKey, login: 'name:alice', mark: 'm-1', date: 12, later: true }), key: `${here().hostKey}\0login name:alice\0${FILE}\0by p pane-a` })
    asked.mockResolvedValue({ username: 'alice', id: 'u-1' })
    await loadWhoami(primaryScope())
    expect(await leftovers(here(), FILE)).toHaveLength(1)
    expect(await rows()).toMatchObject([{ login: 'id:u-1', mark: 'm-1', date: 12, later: true, text: 'theirs' }])
  })

  it('guard: a pinned one is never offered, listed, moved, written over or deleted', async () => {
    const home = draftHome(primaryScope(), 'pane-a')
    await putDraft(home, FILE, 'typed', 'disk')
    // Pinned where this open file writes.
    const pinned = { ...(await rows())[0], text: 'pinned', pinned: 1 }
    await write(pinned)
    expect([await leftovers(home, FILE), await listDrafts(home), await getDraft(home, FILE)]).toEqual([[], [], null])
    expect(await putAside(home, FILE)).toBe(true)
    await putDraft(home, FILE, 'typed on', 'disk')
    expect((await rows()).map((d) => d.text).sort()).toEqual(['pinned', 'typed on'])
    expect(await putAside(home, FILE)).toBe(true)
    expect((await leftovers(home, FILE)).map((l) => l.draft.text)).toEqual(['typed on'])
    await putDraft(home, FILE, 'typed more', 'disk')
    await clearDraft(home, FILE)
    await fileHolds(home, FILE, 'pinned')
    await dropLeftover(pinned)
    expect((await rows()).find((d) => d.pinned)).toEqual(pinned)
    expect((await rows()).map((d) => d.text).sort()).toEqual(['pinned', 'typed on'])
  })

  it('guard: pinned while its login wasn’t known: stays where it is', async () => {
    on(saved())
    await putDraft(here(), FILE, 'mine', 'disk')
    const pinned = { ...(await rows())[0], pinned: true }
    await write(pinned)
    asked.mockResolvedValue({ username: 'alice', id: 'u-1' })
    await loadWhoami(primaryScope())
    await settle()
    expect(await leftovers(here(), FILE)).toEqual([])
    expect(await rows()).toEqual([pinned])
  })
})

describe('text that was left over', () => {
  const put = async (text: string, at: number, path = FILE): Promise<void> => {
    const now = vi.spyOn(Date, 'now').mockReturnValue(at)
    await putDraft(OWN_DRAFTS, path, text, 'disk')
    now.mockRestore()
  }
  const texts = async (path = FILE): Promise<string[]> => (await leftovers(OWN_DRAFTS, path)).map((l) => l.draft.text)

  it('guard: it has a place of its own: neither the next draft nor a save of the file takes it', async () => {
    await put('left', 1)
    restart()
    expect(await texts()).toEqual(['left'])
    await put('new', 2)
    await clearDraft(OWN_DRAFTS, FILE)
    restart()
    expect(await texts()).toEqual(['left'])
  })

  it('guard: several, the newest first; the list has them all', async () => {
    await put('one', 1)
    await texts()
    await put('two', 2)
    restart()
    expect(await texts()).toEqual(['two', 'one'])
    expect((await listDrafts(OWN_DRAFTS)).map((d) => d.text)).toEqual(['two', 'one'])
  })

  it('guard: two views opening the file at once make one of it', async () => {
    await put('left', 1)
    restart()
    await Promise.all([texts(), texts()])
    expect(await texts()).toEqual(['left'])
    expect(await rows()).toHaveLength(1)
  })

  it('guard: dropped while something else is looking: it stays gone', async () => {
    await put('left', 1)
    restart()
    const other = leftovers(OWN_DRAFTS, FILE)
    const [{ draft }] = await leftovers(OWN_DRAFTS, FILE)
    const late = leftovers(OWN_DRAFTS, FILE)
    await dropLeftover(draft)
    await Promise.all([other, late])
    expect(await texts()).toEqual([])
    // Read before it was moved, moved by another one, dropped, and only then moved here.
    await put('left', 2)
    restart()
    const [a, b] = [leftovers(OWN_DRAFTS, FILE), fileHolds(OWN_DRAFTS, FILE, 'left')]
    await Promise.all([a, b])
    expect(await texts()).toEqual([])
  })

  it('guard: dropped, and brought back as it was', async () => {
    await put('left', 1)
    const [{ draft: d }] = await leftovers(OWN_DRAFTS, FILE)
    expect(await dropLeftover(d)).toBe(true)
    expect(await texts()).toEqual([])
    expect(await bringBack(d)).toBe(true)
    restart()
    expect(await leftovers(OWN_DRAFTS, FILE)).toEqual([{ draft: d, sure: true }])
  })

  it('guard: gone once the file holds exactly that text; another one stays', async () => {
    await put('one', 1)
    await texts()
    await put('two', 2)
    await texts()
    await fileHolds(OWN_DRAFTS, FILE, 'one')
    expect(await texts()).toEqual(['two'])
  })

  it('guard: a new start, and the server gives no answer: not offered; with its answer it is there', async () => {
    asked.mockResolvedValue({ id: 'u-1' })
    on(saved())
    await here().ask()
    await putDraft(here(), FILE, 'mine', 'disk')
    await settle()
    restart()
    asked.mockReset()
    asked.mockRejectedValue(unreachable)
    on(saved())
    expect(await getDraft(here(), FILE)).toBeNull()
    expect(await leftovers(here(), FILE)).toEqual([])
    expect((await rows()).map((d) => d.text)).toEqual(['mine'])
    asked.mockResolvedValue({ id: 'u-1' })
    expect((await getDraft(here(), FILE))?.text).toBe('mine')
  })

  describe('another window’s draft', () => {
    const locks = (query: (() => Promise<unknown>) | null): void => void vi.stubGlobal('navigator', query ? { locks: { request: () => new Promise(() => {}), query } } : {})
    const theirs = async (): Promise<string> => {
      await put('theirs', 1)
      const page = (await rows())[0].page!
      restart()
      return page
    }
    const cases = {
      'being typed there': (page: string) => async () => ({ held: [{ name: pageLock(page) }] }),
      'left over there': () => async () => ({ held: [] }),
      'on an engine without locks': () => null,
      'where asking for the locks fails': () => async () => {
        throw new Error('no')
      },
    }
    for (const [name, says] of Object.entries(cases)) {
      const unsure = name.startsWith('on') || name.startsWith('where')
      it(`guard: ${name}: ${name.startsWith('being') ? 'none of ours' : unsure ? 'offered as maybe open, left as it is, never listed' : 'ours to offer and to move'}`, async () => {
        locks(says(await theirs()))
        const before = await rows()
        const found = await leftovers(OWN_DRAFTS, FILE)
        expect(found.map((l) => [l.draft.text, l.sure])).toEqual(name.startsWith('being') ? [] : [['theirs', !unsure]])
        expect((await listDrafts(OWN_DRAFTS)).map((d) => d.text)).toEqual(name.startsWith('left') ? ['theirs'] : [])
        if (!name.startsWith('left')) expect(await rows()).toEqual(before)
      })

      it(`guard: ${name}: typing and saving here neither writes over it nor clears it`, async () => {
        locks(says(await theirs()))
        await put('mine', 2)
        expect((await rows()).map((d) => d.text).sort()).toEqual(['mine', 'theirs'])
        await put('mine more', 3)
        await clearDraft(OWN_DRAFTS, FILE)
        expect((await rows()).map((d) => d.text)).toEqual(['theirs'])
      })
    }

    it('guard: asking for the lock fails, as it can while a page loads: it asks again, and once it has it no more', async () => {
      const names: string[] = []
      const abort = (): Promise<never> => Promise.reject(new DOMException('', 'AbortError'))
      const answers = [abort, abort, () => new Promise(() => {})]
      vi.stubGlobal('navigator', { locks: { request: (name: string) => (names.push(name), answers.shift()!()), query: async () => ({ held: [] }) } })
      vi.useFakeTimers({ toFake: ['setTimeout'] })
      try {
        void putDraft(OWN_DRAFTS, FILE, 'mine', 'disk')
        await vi.advanceTimersByTimeAsync(5000)
      } finally {
        vi.useRealTimers()
      }
      await put('mine more', 2)
      expect(names).toEqual(Array(3).fill(pageLock((await rows())[0].page!)))
    })

    it('guard: both typing in turn: one place for each, however often', async () => {
      const page = await theirs()
      locks(async () => ({ held: [{ name: pageLock(page) }] }))
      for (let i = 0; i < 3; i++) {
        await put(`mine ${i}`, 10 + i)
        // The other window goes on.
        const main = (await rows()).find((d) => d.text.startsWith('theirs'))!
        await new Promise<void>((resolve) => {
          const open = indexedDB.open('k2.editor-drafts')
          open.onsuccess = () => {
            const tx = open.result.transaction('drafts', 'readwrite')
            tx.objectStore('drafts').put({ ...main, text: `theirs ${i}`, savedAt: 20 + i })
            tx.oncomplete = () => (open.result.close(), resolve())
          }
        })
      }
      await put('mine last', 30)
      expect((await rows()).map((d) => d.text).sort()).toEqual(['mine last', 'theirs 2'])
    })

    it('guard: it says when it has changed or gone since', async () => {
      await theirs()
      locks(null)
      const [{ draft }] = await leftovers(OWN_DRAFTS, FILE)
      expect(await unchanged(draft)).toBe(true)
      expect(await dropLeftover(draft)).toBe(true)
      expect(await unchanged(draft)).toBe(false)
    })
  })

  it('guard: put aside beside one kept in memory: nothing stays in memory that the database has', async () => {
    const full = fullDisk()
    on(saved())
    await putDraft(here(), FILE, 'older', 'disk')
    full.mockRestore()
    asked.mockResolvedValue({ username: 'alice', id: 'u-1' })
    await loadWhoami(primaryScope())
    await leftovers(here(), FILE)
    for (const l of await leftovers(here(), FILE)) await dropLeftover(l.draft)
    await new Promise<void>((resolve) => {
      const open = indexedDB.open('k2.editor-drafts')
      open.onsuccess = () => {
        const tx = open.result.transaction('drafts', 'readwrite')
        tx.objectStore('drafts').clear()
        tx.oncomplete = () => (open.result.close(), resolve())
      }
    })
    expect(await leftovers(here(), FILE)).toEqual([])
  })

  it('guard: a draft another window cleared doesn’t come back from this one’s memory', async () => {
    await put('mine', 1)
    await new Promise<void>((resolve) => {
      const open = indexedDB.open('k2.editor-drafts')
      open.onsuccess = () => {
        const tx = open.result.transaction('drafts', 'readwrite')
        tx.objectStore('drafts').clear()
        tx.oncomplete = () => (open.result.close(), resolve())
      }
    })
    expect(await getDraft(OWN_DRAFTS, FILE)).toBeNull()
  })
})

describe('two drafts of one file meet', () => {
  const OLDER = { username: 'alice', owner: false }
  const at = async (time: number, run: () => Promise<unknown>): Promise<void> => {
    const now = vi.spyOn(Date, 'now').mockReturnValue(time)
    await run()
    now.mockRestore()
  }
  /** One under the login's id, one from before the id was known; then the server says it. */
  const meet = async (known: [string, number], unknown: [string, number], inMemory: boolean): Promise<void> => {
    const put = inMemory ? fullDisk() : null
    asked.mockResolvedValue({ ...OLDER, id: 'u-1' })
    on(saved())
    await here().ask()
    await at(known[1], () => putDraft(here(), FILE, known[0], 'disk'))
    // Another session, whose login isn't known yet.
    asked.mockRejectedValue(unreachable)
    on(saved({ username: undefined, token: 't2' }))
    const later = here()
    await at(unknown[1], () => putDraft(later, FILE, unknown[0], 'disk'))
    await settle()
    asked.mockResolvedValue({ id: 'u-1' })
    await loadWhoami(primaryScope())
    await settle()
    put?.mockRestore()
  }
  const all = async (): Promise<string[]> => (await listDrafts(here())).map((d) => d.text)

  for (const inMemory of [false, true])
    describe(inMemory ? 'in this window’s memory' : 'in the database', () => {
      it('guard: the one from before is older: it is left over, not gone', async () => {
        await meet(['known', 2], ['before', 1], inMemory)
        expect(await all()).toEqual(['known', 'before'])
        expect((await getDraft(here(), FILE))?.text).toBe('known')
      })

      it('guard: the one from before is newer: the other is left over, not gone', async () => {
        await meet(['known', 1], ['before', 2], inMemory)
        expect(await all()).toEqual(['before', 'known'])
        expect((await getDraft(here(), FILE))?.text).toBe('before')
      })

      it('guard: the same text: one', async () => {
        await meet(['same', 1], ['same', 2], inMemory)
        expect(await all()).toEqual(['same'])
      })
    })

  for (const [first, second] of [['name', 'id'], ['id', 'name']] as const)
    it(`guard: taken over from the name when the file is opened, the ${second}’s is newer: both are there`, async () => {
      const write = { name: async () => (asked.mockResolvedValue(OLDER), on(saved()), await here().ask(), await putDraft(here(), FILE, 'name', 'disk')), id: async () => (asked.mockResolvedValue({ ...OLDER, id: 'u-1' }), on(saved()), await here().ask(), await putDraft(here(), FILE, 'id', 'disk')) }
      await at(1, write[first])
      await settle()
      restart()
      await at(2, write[second])
      await settle()
      restart()
      asked.mockResolvedValue({ ...OLDER, id: 'u-1' })
      on(saved())
      expect((await getDraft(here(), FILE))?.text).toBe(second)
      expect((await leftovers(here(), FILE)).map((l) => l.draft.text)).toEqual([second, first])
      expect(await rows()).toHaveLength(2)
    })
})

describe('new documents', () => {
  const NEW = '/ws/Untitled.md'
  it('guard: two with one name, and a file of that name, are three drafts', async () => {
    expect(await putDraft(OWN_DRAFTS, NEW, 'one', null, 'doc-1')).toBe(true)
    await putDraft(OWN_DRAFTS, NEW, 'two', null, 'doc-2')
    await putDraft(OWN_DRAFTS, NEW, 'file', 'disk')
    restart()
    expect(await Promise.all(['doc-1', 'doc-2', undefined].map(async (d) => (await getDraft(OWN_DRAFTS, NEW, d))?.text))).toEqual(['one', 'two', 'file'])
    expect((await listDrafts(OWN_DRAFTS)).map((d) => [d.text, d.doc]).sort()).toEqual([['file', undefined], ['one', 'doc-1'], ['two', 'doc-2']])
    for (const l of await leftovers(OWN_DRAFTS, NEW, 'doc-1')) if (l.draft.doc === 'doc-1') await dropLeftover(l.draft)
    expect((await listDrafts(OWN_DRAFTS)).map((d) => d.text).sort()).toEqual(['file', 'two'])
  })

  it('guard: its tab on another computer has no draft there: none, and nothing said', async () => {
    expect(await getDraft(OWN_DRAFTS, NEW, 'doc-1')).toBeNull()
  })

  it('guard: it became a file: what the file lacks goes with it, from what was saved; else nothing is left', async () => {
    await putDraft(OWN_DRAFTS, NEW, 'one more', null, 'doc-1')
    await draftBecameFile(OWN_DRAFTS, NEW, 'doc-1', '/ws/Untitled-2.md', 'one')
    expect(await listDrafts(OWN_DRAFTS)).toMatchObject([{ path: '/ws/Untitled-2.md', text: 'one more', base: 'one' }])
    expect((await listDrafts(OWN_DRAFTS))[0].doc).toBeUndefined()
    await putDraft(OWN_DRAFTS, NEW, 'two', null, 'doc-2')
    await draftBecameFile(OWN_DRAFTS, NEW, 'doc-2', NEW, 'two')
    expect((await listDrafts(OWN_DRAFTS)).map((d) => d.path)).toEqual(['/ws/Untitled-2.md'])
  })

  it('guard: written before the login was known: still that document’s once it is', async () => {
    on(saved())
    await putDraft(here(), NEW, 'one', null, 'doc-1')
    await putDraft(here(), NEW, 'two', null, 'doc-2')
    await settle()
    asked.mockResolvedValue({ id: 'u-1' })
    await loadWhoami(primaryScope())
    await settle()
    expect((await getDraft(here(), NEW, 'doc-1'))?.text).toBe('one')
    expect((await getDraft(here(), NEW, 'doc-2'))?.text).toBe('two')
  })
})

describe('restoreDraft', () => {
  const draft = (text: string, base: string | null): Draft => ({ key: 'k', hostKey: 'local', login: 'owner', path: '/ws/a.md', text, base, savedAt: Date.now(), v: 2 })
  it('the file is as it was: the draft comes back as is', () => {
    expect(restoreDraft(draft('a\nmine\n', 'a\n'), 'a\n', false)).toEqual({ text: 'a\nmine\n', kept: [] })
  })
  it('the file already has the words: nothing to restore', () => {
    expect(restoreDraft(draft('a\n', 'x\n'), 'a\n', false)).toBeNull()
  })
  it('the file changed while K2 was closed: merged, never overwritten', () => {
    const r = restoreDraft(draft('one\ntwo mine\nthree\n', 'one\ntwo\nthree\n'), 'one\ntwo\nthree theirs\n', false)
    expect(r?.text).toBe('one\ntwo mine\nthree theirs\n')
  })
  it('a new file that is still missing: the draft comes back', () => {
    expect(restoreDraft(draft('new words', null), '', true)).toEqual({ text: 'new words', kept: [] })
  })
})
