// @vitest-environment jsdom
// A chat's kept messages belong to the login they were read under: the next
// login never gets them, not for one frame, whatever way the login changed.
import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, renderHook, waitFor } from '@testing-library/react'

type Held = { connectHost(): { token: string } | null }
const env = vi.hoisted(() => ({ web: true, answers: true, says: true, reads: [] as Array<Record<string, unknown>> }))
const tokenOf = (scope: Held): string => scope.connectHost()?.token ?? ''

vi.mock('@/lib/is-web', () => ({ isWebClient: () => env.web }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: (scope: Held, route: string, params: Record<string, unknown>) => {
    if (route === 'auth/whoami') return env.says ? Promise.resolve({ username: tokenOf(scope).split('#')[0] }) : new Promise(() => {})
    if (route !== 'thread') return Promise.reject(new Error(`not mocked: ${route}`))
    env.reads.push(params)
    if (!env.answers) return new Promise(() => {})
    const who = tokenOf(scope).split('#')[0]
    const id = `${who}-1`
    return Promise.resolve({ conversation_id: `c-${who}`, has_more: false, items: [{ collection: 'thread', seq: 1, id, doc: { id, kind: 'text', from: 'atlas', body: `for ${who}` } }] })
  },
  daemonCliPost: async (_s: unknown, route: string) => {
    throw new Error(`not mocked: ${route}`)
  },
}))
vi.mock('@/kessel/daemon-ws', () => ({
  getDaemonWs: async () => {
    throw new Error('no socket in this test')
  },
  daemonWsBase: () => 'ws://test',
}))
vi.mock('@/stores/unread', () => ({ useAutoMarkRead: () => {} }))
vi.mock('./threadViewing', () => ({
  createViewingSender: () => ({ update() {}, dispose() {}, socketOpened() {} }),
  windowIsLookedAt: () => true,
}))

import { primaryScope } from '@/kessel/server-scope'
import { resetSharedWhoamiForTests } from '@/lib/shared-whoami'
import { noteSignedInAs, resetSignedInAsForTests } from '@/lib/signed-in-as'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { persistWebSessionToken } from '@/web/session-token'
import { useOverlayThread } from './useOverlayThread'
import { resetThreadReadsForTests } from './threadRead'
import { configureOutboxForTests, resetOutboxForTests } from './threadOutbox'
import { flushThreadViewWritesForTests, listThreadViews, readPendingSends, resetThreadViewCacheForTests, savePendingSend } from './threadViewCache'

const ENTRY: ConnectHost = { id: 'one', label: 'Studio', hostname: 'studio.example', port: 443, secure: true, token: '', remember: false, lastConnectedAt: null }

/** What the page holds; `asked`: the gate asked the server who it is. */
function holds(token: string, username?: string, asked = true): void {
  const host = { ...ENTRY, token, username }
  persistWebSessionToken(token)
  if (asked && token) noteSignedInAs(token, { username: token.split('#')[0] })
  useConnectHostStore.setState({ activeHost: host, hosts: [host] })
}
/** Let everything that is under way come to rest: turns of the event loop, not
 *  a time, so a busy computer changes nothing. */
const settle = (): Promise<void> =>
  act(async () => {
    for (let turn = 0; turn < 80; turn++) await new Promise((r) => setTimeout(r, 0))
  })
async function reload(token: string, username?: string, asked = true): Promise<void> {
  cleanup()
  await settle()
  await flushThreadViewWritesForTests()
  await resetThreadViewCacheForTests({ keepDisk: true })
  resetThreadReadsForTests()
  resetOutboxForTests()
  resetSignedInAsForTests()
  resetSharedWhoamiForTests()
  holds(token, username, asked)
}
/** Everything drawn in the chat, frame by frame. */
function opens(): { frames: string[][]; now: () => ReturnType<typeof useOverlayThread> } {
  const frames: string[][] = []
  const { result } = renderHook(() => {
    const r = useOverlayThread({ scope: primaryScope(), addr: 'atlas', conversationId: null, enabled: true })
    frames.push(r.items.map((i) => String(i.doc.body)))
    return r
  })
  return { frames, now: () => result.current }
}
const said = (frames: string[][]): Set<string> => new Set(frames.flat())
/** A reads the chat with the server there; the copy lands on disk. */
async function aReads(): Promise<void> {
  const { now } = opens()
  await waitFor(() => expect(now().items.map((i) => i.doc.body)).toEqual(['for a']))
  await flushThreadViewWritesForTests()
  expect((await listThreadViews()).map((v) => v.login)).toEqual(['a'])
}
/** The server is out of reach: only what is kept can show. */
async function away(): Promise<string[][]> {
  env.answers = false
  const { frames } = opens()
  await settle()
  return frames
}

beforeEach(async () => {
  ;(globalThis as { indexedDB: IDBFactory }).indexedDB = new IDBFactory()
  Object.assign(env, { web: true, answers: true, says: true, reads: [] })
  sessionStorage.clear()
  configureOutboxForTests({ autoTimers: false })
  resetOutboxForTests()
  resetThreadReadsForTests()
  resetSignedInAsForTests()
  resetSharedWhoamiForTests()
  await resetThreadViewCacheForTests({ keepDisk: true })
  vi.spyOn(console, 'warn').mockImplementation(() => {})
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

describe('the next login never sees a frame of the last one', () => {
  it('A closes the tab without signing out, B signs in; A comes back and sees A’s own', async () => {
    holds('a#1', 'a')
    await aReads()
    sessionStorage.clear()
    await reload('b#1', 'b')
    expect(said(await away())).toEqual(new Set())
    await reload('a#2', 'a')
    expect(said(await away())).toEqual(new Set(['for a']))
  })

  it('reload, sign-out before a Thread was opened, B signs in; A’s copies are gone', async () => {
    holds('a#1', 'a')
    await aReads()
    await reload('a#1')
    // What the app does at its start (the catch-up lists what is kept).
    await listThreadViews()
    holds('')
    await settle()
    expect(await listThreadViews()).toEqual([])
    holds('b#1', 'b')
    expect(said(await away())).toEqual(new Set())
  })

  it('the session had ended before the page opened, B signs in on the login screen', async () => {
    holds('a#1', 'a')
    await aReads()
    await reload('', 'a')
    expect(said(await away())).toEqual(new Set())
    cleanup()
    holds('b#1', 'b')
    expect(said(await away())).toEqual(new Set())
  })

  it('B signs in while the chat stays open: nothing of A in any frame, nothing of A saved as B’s', async () => {
    holds('a#1', 'a')
    const { frames, now } = opens()
    await waitFor(() => expect(now().items).toHaveLength(1))
    await flushThreadViewWritesForTests()
    frames.length = 0
    act(() => holds('b#1', 'b'))
    await waitFor(() => expect(now().items.map((i) => i.doc.body)).toEqual(['for b']))
    expect(said(frames)).toEqual(new Set(['for b']))
    await flushThreadViewWritesForTests()
    expect((await listThreadViews()).map((v) => [v.login, v.conversationId])).toEqual([['b', 'c-b']])
  })

  it('a sign-in sets the session first, then the name: nobody’s copies are lost by it', async () => {
    holds('a#1', 'a')
    await aReads()
    await reload('', 'a')
    await listThreadViews()
    // As the login screen does it: the new session under the last typed name.
    holds('b#1', 'a', false)
    holds('b#1', 'b', false)
    await settle()
    expect((await listThreadViews()).map((v) => v.login)).toEqual(['a'])
    await reload('a#2', 'a')
    expect(said(await away())).toEqual(new Set(['for a']))
  })

  it('the desktop app, two logins on one server: each its own', async () => {
    env.web = false
    holds('a#1', 'a')
    await aReads()
    await reload('b#1', 'b')
    expect(said(await away())).toEqual(new Set())
    await reload('a#1', 'a')
    expect(said(await away())).toEqual(new Set(['for a']))
  })

  it('two tabs, two logins: each saves and sees its own; B’s sign-out leaves A’s', async () => {
    holds('a#1', 'a')
    await aReads()
    sessionStorage.clear()
    await reload('b#1', 'b')
    const { now } = opens()
    await waitFor(() => expect(now().items.map((i) => i.doc.body)).toEqual(['for b']))
    await flushThreadViewWritesForTests()
    expect((await listThreadViews()).map((v) => v.login).sort()).toEqual(['a', 'b'])
    act(() => holds('', 'b'))
    await waitFor(async () => expect((await listThreadViews()).map((v) => v.login)).toEqual(['a']))
  })
})

describe('a page asks who is signed in before it draws a kept copy', () => {
  it('asked by the gate: the copy is in the first frame that can have it; not asked yet: only after the answer', async () => {
    holds('a#1', 'a')
    await aReads()
    await reload('a#1', undefined, false)
    expect(said(await away())).toEqual(new Set(['for a']))
  })

  it('the server can’t be asked: no copy, the usual loading state, and nothing hangs on it', async () => {
    holds('a#1', 'a')
    await aReads()
    await reload('a#1', undefined, false)
    env.says = false
    env.answers = false
    const { frames, now } = opens()
    await settle()
    expect(said(frames)).toEqual(new Set())
    expect(now().loaded).toBe(false)
    expect(now().error).toBeNull()
    // The read of the chat itself went out beside the question.
    expect(env.reads.length).toBeGreaterThan(0)
    cleanup()
    // The read that got no answer ended (views share one read).
    resetThreadReadsForTests()
    env.answers = true
    const again = opens()
    await waitFor(() => expect(again.now().items.map((i) => i.doc.body)).toEqual(['for a']))
  })

  it('not known who is there: what is read isn’t kept', async () => {
    env.says = false
    holds('a#1', 'a', false)
    const { now } = opens()
    await waitFor(() => expect(now().items).toHaveLength(1))
    await flushThreadViewWritesForTests()
    expect(await listThreadViews()).toEqual([])
  })
})

describe('what is on disk', () => {
  const open = (): Promise<IDBDatabase> =>
    new Promise((resolve, reject) => {
      const r = indexedDB.open('k2.thread-view-cache', 3)
      r.onupgradeneeded = () => {
        const t = r.result.createObjectStore('threads', { keyPath: 'key' })
        t.createIndex('savedAt', 'savedAt')
        t.createIndex('hostKey', 'hostKey')
        r.result.createObjectStore('meta', { keyPath: 'key' })
        r.result.createObjectStore('outbox', { keyPath: 'clientMsgId' })
      }
      r.onsuccess = () => resolve(r.result)
      r.onerror = () => reject(r.error)
    })
  const keys = async (): Promise<string[]> => {
    const db = await open()
    const all = await Promise.all(
      ['threads', 'meta'].map((n) => new Promise<string[]>((res) => (db.transaction(n).objectStore(n).getAllKeys().onsuccess = (e) => res((e.target as IDBRequest<string[]>).result)))),
    )
    db.close()
    return all.flat()
  }

  it('rows without a login are never shown, and deleted; the unsent posts beside them stay', async () => {
    const db = await open()
    await new Promise<void>((resolve) => {
      const tx = db.transaction(['threads', 'meta', 'outbox'], 'readwrite')
      const row = { key: 'studio.example|atlas', hostKey: 'studio.example', addr: 'atlas', conversationId: 'c-a', savedAt: 5, v: 3 }
      tx.objectStore('threads').put({ ...row, items: [{ collection: 'thread', seq: 1, id: 'x', doc: { id: 'x', kind: 'text', from: 'atlas', body: 'whose?' } }], hasMore: false })
      tx.objectStore('meta').put({ ...row, bytes: 90, cursor: 1 })
      tx.objectStore('outbox').put({ clientMsgId: 'e'.repeat(32), hostKey: 'studio.example', addr: 'zeno', text: 'unsent', body: {}, keyed: true, createdAtSec: 1, state: 'waiting', attempts: 0, login: 'a', v: 1 })
      tx.oncomplete = () => resolve()
    })
    db.close()
    holds('a#1', 'a')
    expect(said(await away())).toEqual(new Set())
    expect(await keys()).toEqual([])
    expect((await readPendingSends()).map((r) => r.text)).toEqual(['unsent'])
  })

  it('signing out deletes the copies and leaves the unsent posts', async () => {
    holds('a#1', 'a')
    await aReads()
    await savePendingSend({ clientMsgId: 'e'.repeat(32), hostKey: 'studio.example', addr: 'zeno', text: 'unsent', body: {}, keyed: true, createdAtSec: 1, state: 'waiting', attempts: 0, login: 'a', v: 1 })
    act(() => holds('', 'a'))
    await waitFor(async () => expect(await keys()).toEqual([]))
    expect((await readPendingSends()).map((r) => r.text)).toEqual(['unsent'])
  })

  it('storage is full: nothing kept for B, nothing of A for B, and the chat works', async () => {
    holds('a#1', 'a')
    await aReads()
    await reload('b#1', 'b')
    const put = vi.spyOn(IDBObjectStore.prototype, 'put').mockImplementation(() => {
      throw new DOMException('full', 'QuotaExceededError')
    })
    const { frames, now } = opens()
    await waitFor(() => expect(now().items.map((i) => i.doc.body)).toEqual(['for b']))
    await flushThreadViewWritesForTests()
    expect(put).toHaveBeenCalled()
    expect(said(frames)).toEqual(new Set(['for b']))
    put.mockRestore()
    await reload('b#1', 'b')
    expect(said(await away())).toEqual(new Set())
  })
})
