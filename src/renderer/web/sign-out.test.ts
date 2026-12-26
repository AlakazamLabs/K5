// @vitest-environment jsdom
// Signing out of the web client ends the page's own session. The server here
// knows sessions and the browser's one cookie, and takes `Authorization`
// before the cookie.
import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

const env = vi.hoisted(() => ({ web: true }))
vi.mock('@/lib/is-web', () => ({ isWebClient: () => env.web }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))

import { logoutWebSession, persistWebSessionToken, readWebSessionToken } from './session-token'
import { flushThreadViewWritesForTests, listThreadViews, readPendingSends, resetThreadViewCacheForTests, savePendingSend, saveThreadView } from '@/components/SessionView/threadViewCache'
import { noteSignedInAs } from '@/lib/signed-in-as'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

const BASE = 'https://studio.example'
const HOST: ConnectHost = { id: 'web-same-origin', label: 'Studio', hostname: 'studio.example', port: 443, secure: true, username: 'a', token: '', remember: false, lastConnectedAt: null }
const server = { live: new Set<string>(), cookie: '', asked: [] as Array<{ url: string; bearer: string | null; stored: string }>, gate: null as Promise<void> | null }

beforeEach(() => {
  env.web = true
  Object.assign(server, { live: new Set(['key-a', 'key-b']), cookie: 'key-b', asked: [], gate: null })
  sessionStorage.clear()
  vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
    // The app reads its settings and more here too; only sign-outs count.
    if (!url.endsWith('/cli/auth/logout')) return new Response('{}', { status: 404 })
    const h = new Headers(init.headers)
    const bearer = h.get('Authorization')?.replace('Bearer ', '') ?? null
    server.asked.push({ url, bearer, stored: JSON.stringify({ ...sessionStorage }) })
    expect([init.method, init.credentials, h.get('X-K2-Client')]).toEqual(['POST', 'include', 'web'])
    if (server.gate) await server.gate
    server.live.delete(bearer ?? server.cookie)
    return new Response('{"success":true}', { status: 200 })
  })
})
afterEach(() => {
  vi.unstubAllGlobals()
  useConnectHostStore.setState({ activeHost: 'local', hosts: [], pendingSignIn: null })
})

/** This tab is A's; the cookie is that of B, who signed in later in another. */
function tabOfA(): void {
  persistWebSessionToken('key-a')
  const host = { ...HOST, token: 'key-a' }
  useConnectHostStore.setState({ activeHost: host, hosts: [host] })
}
const settled = (): Promise<void> => new Promise((r) => setTimeout(r, 0))

it('two tabs, two logins: signing out in one ends its own session, never the other tab’s', async () => {
  tabOfA()
  useConnectHostStore.getState().expireSession(HOST.id)
  await settled()
  expect([...server.live]).toEqual(['key-b'])
  expect(server.asked).toHaveLength(1)
  // In a header, never in the address, and forgotten by the page before that.
  expect(server.asked[0]).toMatchObject({ url: `${BASE}/cli/auth/logout`, bearer: 'key-a' })
  expect(server.asked[0].stored).not.toContain('key-a')
})

it('signing out forgets this login’s kept chats, not another’s, and keeps the unsent messages', async () => {
  ;(globalThis as { indexedDB: IDBFactory }).indexedDB = new IDBFactory()
  await resetThreadViewCacheForTests({ keepDisk: true })
  tabOfA()
  noteSignedInAs('key-a', { username: 'a' })
  for (const login of ['a', 'b']) {
    const id = `${login}1`
    saveThreadView({ hostKey: 'studio.example', login }, 'atlas', 'c1', [{ collection: 'thread', seq: 1, id, doc: { id, kind: 'text', from: 'atlas', body: `for ${login}` } }])
  }
  await savePendingSend({ clientMsgId: 'e'.repeat(32), hostKey: 'studio.example', addr: 'atlas', text: 'unsent', body: {}, keyed: true, createdAtSec: 1, state: 'waiting', attempts: 0, login: 'a', v: 1 })
  await flushThreadViewWritesForTests()
  expect((await listThreadViews()).map((v) => v.login).sort()).toEqual(['a', 'b'])
  useConnectHostStore.getState().expireSession(HOST.id)
  await vi.waitFor(async () => expect((await listThreadViews()).map((v) => v.login)).toEqual(['b']))
  expect((await readPendingSends()).map((r) => [r.text, r.login, r.state])).toEqual([['unsent', 'a', 'waiting']])
  expect([...server.live]).toEqual(['key-b'])
  await resetThreadViewCacheForTests({ keepDisk: true })
})

it('called without a session: the one this tab holds', async () => {
  tabOfA()
  await logoutWebSession(BASE)
  expect([...server.live]).toEqual(['key-b'])
})

it('a session the server ended already: nothing else ends', async () => {
  tabOfA()
  server.live.delete('key-a')
  await logoutWebSession(BASE)
  expect([...server.live]).toEqual(['key-b'])
  expect(readWebSessionToken()).toBe('')
})

it('a page with no session of its own signs out the cookie’s', async () => {
  await logoutWebSession(BASE)
  expect(server.asked.map((a) => a.bearer)).toEqual([null])
  expect([...server.live]).toEqual(['key-a'])
})

it('somebody signs in here while the answer is on its way: they stay signed in', async () => {
  tabOfA()
  let go!: () => void
  server.gate = new Promise<void>((r) => (go = r))
  const done = logoutWebSession(BASE)
  persistWebSessionToken('key-c')
  go()
  await done
  expect(readWebSessionToken()).toBe('key-c')
})

it('the desktop app sends nothing', async () => {
  env.web = false
  await logoutWebSession(BASE, 'key-a')
  expect(server.asked).toEqual([])
})
