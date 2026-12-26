// @vitest-environment jsdom
// An unsent post belongs to the login that wrote it: under another login on
// the same server it is neither sent nor shown, whatever way the login
// changed, and it goes out when its own login is back.
import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, renderHook, waitFor } from '@testing-library/react'

const env = vi.hoisted(() => ({ web: true, reachable: false, says: true, posts: [] as Array<{ as: string; text: string }>, ids: new Set<string>() }))

vi.mock('@/lib/is-web', () => ({ isWebClient: () => env.web }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
/** The server knows people by their session, never by what a page says. */
const tokenOf = (scope: { connectHost(): { token: string } | null }): string => scope.connectHost()?.token ?? ''
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: async (scope: { connectHost(): { token: string } | null }, route: string) => {
    if (route === 'auth/whoami') {
      if (!env.says) throw new Error('404: this server has no such route')
      return { username: tokenOf(scope).split('#')[0], owner: false }
    }
    if (route === 'thread') return { conversation_id: '', has_more: false, items: [] }
    throw new Error(`not mocked: ${route}`)
  },
  daemonCliPost: async (scope: { connectHost(): { token: string } | null }, route: string, body: { text: string; clientMsgId: string }) => {
    if (route !== 'thread/post') throw new Error(`not mocked: ${route}`)
    if (!env.reachable) throw new TypeError('Failed to fetch')
    // The server never posts one id twice.
    if (env.ids.has(body.clientMsgId)) return { ok: true, id: `s-${body.clientMsgId}`, seq: 1, conversation_id: '', duplicate: true }
    env.ids.add(body.clientMsgId)
    env.posts.push({ as: tokenOf(scope).split('#')[0], text: body.text })
    return { ok: true, id: `s${env.posts.length}`, seq: env.posts.length, conversation_id: '' }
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

import { persistWebSessionToken, webSessionMark } from '@/web/session-token'
import { primaryScope } from '@/kessel/server-scope'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { resetSharedWhoamiForTests } from '@/lib/shared-whoami'
import { resetSignedInAsForTests } from '@/lib/signed-in-as'
import { useOverlayThread } from './useOverlayThread'
import { discardThreadPost, postThreadCompose, retryThreadPost } from './overlayThread'
import { configureOutboxForTests, kickOutbox, resetOutboxForTests } from './threadOutbox'
import { readPendingSends, savePendingSend, resetThreadViewCacheForTests } from './threadViewCache'

const ENTRY: ConnectHost = { id: 'one', label: 'Studio', hostname: 'studio.example', port: 443, secure: true, token: '', remember: false, lastConnectedAt: null }

/** What the page holds: a session, and the name typed for it (a reload keeps
 *  the session and forgets the name). */
function holds(token: string, username?: string, id = 'one'): void {
  const host = { ...ENTRY, id, token, username }
  persistWebSessionToken(token)
  useConnectHostStore.setState((s) => ({ activeHost: host, hosts: [host, ...s.hosts.filter((h) => h.id !== id)] }))
}
/** Let everything that is under way come to rest: turns of the event loop, not
 *  a time, so a busy computer changes nothing. */
const settle = (): Promise<void> =>
  act(async () => {
    for (let turn = 0; turn < 80; turn++) await new Promise((r) => setTimeout(r, 0))
  })
/** A reload: this window's memory goes, the browser's storage stays. */
async function reload(token: string, username?: string): Promise<void> {
  cleanup()
  await settle()
  await resetThreadViewCacheForTests({ keepDisk: true })
  resetOutboxForTests()
  resetSignedInAsForTests()
  resetSharedWhoamiForTests()
  holds(token, username)
}
const open = (): void => {
  renderHook(() => useOverlayThread({ scope: primaryScope(), addr: 'atlas', conversationId: null, enabled: true }))
}

/** A post while the server is out of reach: it stays, unsent. */
async function writes(text: string): Promise<void> {
  open()
  await settle()
  await act(async () => void (await postThreadCompose(primaryScope(), 'atlas', text, null, { pending: true })))
  expect(await readPendingSends()).toHaveLength(1)
}
/** Every unsent bubble the view drew, from its first frame on. */
async function drawnUnder(): Promise<string[]> {
  const drawn: string[] = []
  renderHook(() => {
    const r = useOverlayThread({ scope: primaryScope(), addr: 'atlas', conversationId: null, enabled: true })
    for (const o of r.outbox) drawn.push(String(o.doc.body))
    return r
  })
  await settle()
  return drawn
}

beforeEach(async () => {
  ;(globalThis as { indexedDB: IDBFactory }).indexedDB = new IDBFactory()
  Object.assign(env, { web: true, reachable: false, says: true, posts: [], ids: new Set() })
  sessionStorage.clear()
  configureOutboxForTests({ autoTimers: false })
  resetOutboxForTests()
  await resetThreadViewCacheForTests({ keepDisk: true })
  useConnectHostStore.setState({ hosts: [], activeHost: 'local' })
  vi.spyOn(console, 'warn').mockImplementation(() => {})
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

/** B is signed in and the server is back: nothing of A's; then A is back. */
async function onlyForA(backAsA: () => Promise<void>): Promise<void> {
  env.reachable = true
  const drawn = await drawnUnder()
  expect({ posted: env.posts, drawn }).toEqual({ posted: [], drawn: [] })
  expect((await readPendingSends())[0]).toMatchObject({ text: 'for A only', state: 'waiting' })
  await backAsA()
  await drawnUnder()
  await waitFor(() => expect(env.posts).toEqual([{ as: 'a', text: 'for A only' }]))
  await waitFor(async () => expect(await readPendingSends()).toEqual([]))
}

/** One person, the server back: shown while it waits, sent once. */
async function goesOnce(as: string, text = 'for A only'): Promise<void> {
  env.reachable = true
  expect(await drawnUnder()).toContain(text)
  await waitFor(() => expect(env.posts).toEqual([{ as, text }]))
  await waitFor(async () => expect(await readPendingSends()).toEqual([]))
}

describe('an unsent post under another login is neither shown nor sent, and goes when its own login is back', () => {
  it('A waits, reload, sign-out before a Thread was opened, B signs in', async () => {
    holds('a#1', 'a')
    await writes('for A only')
    await reload('a#1')
    holds('')
    holds('b#1', 'b')
    await onlyForA(() => reload('a#2', 'a'))
  })

  it('A waits, the session ended, B signs in on the login screen', async () => {
    holds('a#1', 'a')
    await writes('for A only')
    await reload('', 'a')
    holds('b#1', 'b')
    await onlyForA(() => reload('a#2', 'a'))
  })

  it('A wrote after a reload, B is there after a reload: no page has a name', async () => {
    await reload('a#1')
    await writes('for A only')
    await reload('b#1')
    await onlyForA(() => reload('a#2'))
  })

  it('A waits, B signs in while the same Thread stays open', async () => {
    holds('a#1', 'a')
    await writes('for A only')
    env.reachable = true
    const drawn: string[] = []
    renderHook(() => {
      const r = useOverlayThread({ scope: primaryScope(), addr: 'atlas', conversationId: null, enabled: true })
      if (tokenOf(primaryScope()).startsWith('b')) for (const o of r.outbox) drawn.push(String(o.doc.body))
      return r
    })
    act(() => holds('b#1', 'b'))
    env.posts = []
    await settle()
    expect(drawn).toEqual([])
    expect(env.posts.filter((p) => p.as === 'b')).toEqual([])
  })

  it('a tab without a session of its own (cookie only)', async () => {
    holds('a#1', 'a')
    await writes('for A only')
    await reload('')
    await onlyForA(() => reload('a#2', 'a'))
  })

  it('the desktop app, two logins on one server: it waits, and never turns to "Not sent"', async () => {
    env.web = false
    holds('a#1', 'a')
    await writes('for A only')
    await reload('b#1', 'b')
    await onlyForA(() => reload('a#1', 'a'))
  })

  it("holds up nobody: B's own post goes while A's waits", async () => {
    holds('a#1', 'a')
    await writes('for A only')
    await reload('b#1', 'b')
    env.reachable = true
    await drawnUnder()
    await act(async () => void (await postThreadCompose(primaryScope(), 'atlas', 'from B', null, { pending: true })))
    expect(env.posts).toEqual([{ as: 'b', text: 'from B' }])
    // Also when B's has to wait: it goes by itself, past A's older one.
    env.reachable = false
    await act(async () => void (await postThreadCompose(primaryScope(), 'atlas', 'later from B', null, { pending: true })))
    env.reachable = true
    await act(async () => void (await kickOutbox({ force: true })))
    expect(env.posts.map((p) => [p.as, p.text])).toEqual([['b', 'from B'], ['b', 'later from B']])
    expect((await readPendingSends()).map((r) => r.text)).toEqual(['for A only'])
  })
})

describe('a post written while the page does not know the name', () => {
  it('takes the name when the server says it to the same session; B gets nothing; A in a new session sends it', async () => {
    env.says = false
    holds('a#1', 'a')
    await writes('for A only')
    expect((await readPendingSends())[0].login).toBe('')
    env.says = true
    await reload('a#1')
    await drawnUnder()
    await waitFor(async () => expect((await readPendingSends())[0].login).toBe('a'))
    await reload('b#1', 'b')
    await onlyForA(() => reload('a#2', 'a'))
  })

  it('another session never gives it a name, never sends it, never shows its words: one "Not sent" without them', async () => {
    env.says = false
    holds('a#1', 'a')
    await writes('for A only')
    env.says = true
    env.reachable = true
    await reload('b#1', 'b')
    expect(new Set(await drawnUnder())).toEqual(new Set(['…']))
    expect(env.posts).toEqual([])
    expect((await readPendingSends())[0]).toMatchObject({ login: '', state: 'waiting', text: 'for A only' })
  })
})

describe('posts saved without a login or session', () => {
  /** Rows stored with an empty login and no session mark. */
  async function unnamed(id: string, text: string): Promise<void> {
    await savePendingSend({ clientMsgId: id.repeat(32), hostKey: 'studio.example', addr: 'atlas', text, body: { addr: 'atlas', text, via: 'compose', clientMsgId: id.repeat(32) }, keyed: true, createdAtSec: 1, state: 'waiting', attempts: 1, login: '', v: 1 })
  }

  it('stay saved and unsent; the chat shows one "Not sent" with no words and nothing to press', async () => {
    await unnamed('a', 'first')
    await unnamed('b', 'second')
    await reload('a#1', 'a')
    env.reachable = true
    const { result } = renderHook(() => useOverlayThread({ scope: primaryScope(), addr: 'atlas', conversationId: null, enabled: true }))
    await settle()
    expect(result.current.outbox.map((o) => [o.doc.body, o.pending?.state, o.pending?.unnamed])).toEqual([['…', 'failed', true]])
    expect(JSON.stringify(result.current.outbox)).not.toMatch(/first|second/)
    expect(env.posts).toEqual([])
    expect((await readPendingSends()).map((r) => [r.text, r.state])).toEqual([['first', 'waiting'], ['second', 'waiting']])
  })

  it('hold up nobody, and nothing shows in a tab without a session', async () => {
    await unnamed('a', 'first')
    await reload('')
    expect(await drawnUnder()).toEqual([])
    await reload('a#1', 'a')
    env.reachable = true
    await drawnUnder()
    await act(async () => void (await postThreadCompose(primaryScope(), 'atlas', 'new', null, { pending: true })))
    expect(env.posts).toEqual([{ as: 'a', text: 'new' }])
  })

  it('the desktop app, a server saved with a key and no name: its own are sent', async () => {
    env.web = false
    await unnamed('a', 'for A only')
    await reload('a#1')
    await goesOnce('a')
  })
})

describe('one person in their browser', () => {
  it('signs in, writes out of reach, reloads: shown, sent once', async () => {
    holds('a#1', 'a')
    await writes('for A only')
    await reload('a#1')
    await goesOnce('a')
  })

  it('writes after a reload, reloads again: shown, sent once', async () => {
    await reload('a#1')
    await writes('for A only')
    await reload('a#1')
    await goesOnce('a')
  })

  it('the server never says who is signed in: the same session still sends its own', async () => {
    env.says = false
    await reload('a#1')
    await writes('for A only')
    await reload('a#1')
    await goesOnce('a')
  })

  it('two tabs: B in one sees nothing of A in the other; A in both sends once', async () => {
    holds('a#1', 'a')
    await writes('for A only')
    // Another tab of the same browser: its own session, the same storage.
    const tabOfA = { ...sessionStorage }
    sessionStorage.clear()
    await reload('b#1', 'b')
    env.reachable = true
    expect(await drawnUnder()).toEqual([])
    expect(env.posts).toEqual([])
    // Two tabs of A read the same row; both send it, under the one id.
    const row = (await readPendingSends())[0]
    sessionStorage.clear()
    for (const [k, v] of Object.entries(tabOfA)) sessionStorage.setItem(k, v)
    await reload('a#1', 'a')
    await drawnUnder()
    await savePendingSend(row)
    await reload('a#3', 'a')
    await drawnUnder()
    expect(env.posts).toEqual([{ as: 'a', text: 'for A only' }])
  })
})

// Schema v1 outbox rows without a session field: '' is this computer's own server, or a row saved without a resolved username.
describe('v1 outbox rows without a session field', () => {
  async function store(rows: Array<{ id: string; hostKey: string; login: string; state: string; error?: string }>): Promise<void> {
    const db = await new Promise<IDBDatabase>((resolve, reject) => {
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
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction('outbox', 'readwrite')
      rows.forEach(({ id, hostKey, login, state, error }, i) =>
        tx.objectStore('outbox').put({
          clientMsgId: id.repeat(32),
          hostKey,
          addr: 'atlas',
          text: `row ${state}`,
          body: { addr: 'atlas', text: `row ${state}`, via: 'compose', clientMsgId: id.repeat(32) },
          keyed: true,
          createdAtSec: Math.floor(Date.now() / 1000) - 60 + i,
          state,
          ...(error ? { error } : {}),
          attempts: 1,
          login,
          afterSeq: 4,
          v: 1,
        }),
      )
      tx.oncomplete = () => resolve()
      tx.onerror = () => reject(tx.error)
    })
    db.close()
  }
  /** Shown with their words, and nothing of the quiet sign. */
  async function shownAndSent(as: string): Promise<void> {
    const { result } = renderHook(() => useOverlayThread({ scope: primaryScope(), addr: 'atlas', conversationId: null, enabled: true }))
    await settle()
    expect(result.current.outbox.map((o) => [o.doc.body, o.pending?.state, o.pending?.unnamed])).toEqual([
      ['row waiting', 'waiting', undefined],
      ['row failed', 'failed', undefined],
    ])
    // The server is back: what waits goes by itself, "Not sent" on Retry.
    env.reachable = true
    await act(async () => void (await kickOutbox({ force: true })))
    expect(env.posts).toEqual([{ as, text: 'row waiting' }])
    await act(async () => void (await retryThreadPost('f'.repeat(32))))
    expect(env.posts).toEqual([{ as, text: 'row waiting' }, { as, text: 'row failed' }])
    expect(await readPendingSends()).toEqual([])
  }

  it('with its login, in a browser: that login has its words, Retry and Delete', async () => {
    await store([
      { id: 'a', hostKey: 'studio.example', login: 'a', state: 'waiting' },
      { id: 'f', hostKey: 'studio.example', login: 'a', state: 'failed', error: 'no' },
    ])
    await reload('a#1', 'A')
    await shownAndSent('a')
  })

  it("the desktop app on this computer's own server ('' is its login): shown with their words, and sent", async () => {
    env.web = false
    await store([
      { id: 'a', hostKey: 'local', login: '', state: 'waiting' },
      { id: 'f', hostKey: 'local', login: '', state: 'failed', error: 'no' },
    ])
    useConnectHostStore.setState({ activeHost: 'local', hosts: [] })
    await shownAndSent('')
  })

  it("this computer's own server: Delete takes it away", async () => {
    env.web = false
    await store([{ id: 'f', hostKey: 'local', login: '', state: 'failed', error: 'no' }])
    useConnectHostStore.setState({ activeHost: 'local', hosts: [] })
    expect(await drawnUnder()).toContain('row failed')
    act(() => discardThreadPost('f'.repeat(32)))
    await waitFor(async () => expect(await readPendingSends()).toEqual([]))
    expect(env.posts).toEqual([])
  })
})

it('signing out with a post waiting neither sends nor loses it', async () => {
  holds('a#1', 'a')
  await writes('for A only')
  env.reachable = true
  act(() => holds('', 'a'))
  await settle()
  expect(env.posts).toEqual([])
  expect((await readPendingSends()).map((r) => [r.text, r.state])).toEqual([['for A only', 'waiting']])
  await reload('a#2', 'a')
  await goesOnce('a')
})

it('a duplicated tab has the same session and mark; once somebody else signs in there, another mark', async () => {
  env.says = false
  holds('a#1', 'a')
  await writes('for A only')
  // The browser copies the tab's session storage.
  const copy = { ...sessionStorage }
  const mark = webSessionMark('a#1')
  sessionStorage.clear()
  for (const [k, v] of Object.entries(copy)) sessionStorage.setItem(k, v)
  expect(webSessionMark('a#1')).toBe(mark)
  env.reachable = true
  await reload('b#1', 'b')
  expect(webSessionMark('b#1')).not.toBe(mark)
  expect(new Set(await drawnUnder())).toEqual(new Set(['…']))
  expect(env.posts).toEqual([])
})

it("a post whose session is gone and whose name never came shows the sign, to its own writer's next session too", async () => {
  env.says = false
  holds('a#1', 'a')
  await writes('for A only')
  env.says = true
  env.reachable = true
  await reload('a#2', 'a')
  expect(new Set(await drawnUnder())).toEqual(new Set(['…']))
  expect(env.posts).toEqual([])
  expect((await readPendingSends()).map((r) => [r.text, r.state])).toEqual([['for A only', 'waiting']])
})

it('a session is known by a random mark: the same after a reload, another after a sign-in, nothing of the token in it', () => {
  persistWebSessionToken('a#1')
  const mark = webSessionMark('a#1')
  expect(mark).toMatch(/^[0-9a-f]{32}$/)
  expect(webSessionMark('a#1')).toBe(mark)
  expect(webSessionMark('b#1')).toBeNull()
  persistWebSessionToken('b#1')
  expect(webSessionMark('b#1')).not.toBe(mark)
  persistWebSessionToken('')
  expect(webSessionMark('')).toBeNull()
})
