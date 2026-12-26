// @vitest-environment jsdom
// The real request layer: a post that waits for a free connection while
// somebody else signs in never leaves with the new session.
import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

vi.mock('@/lib/is-web', () => ({ isWebClient: () => true }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))

import { daemonCliGet } from '@/lib/daemon-cli'
import { primaryScope } from '@/kessel/server-scope'
import { noteSignedInAs, resetSignedInAsForTests } from '@/lib/signed-in-as'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { persistWebSessionToken } from '@/web/session-token'
import { postThreadCompose } from './overlayThread'
import { configureOutboxForTests, kickOutbox, resetOutboxForTests } from './threadOutbox'
import { readPendingSends, resetThreadViewCacheForTests } from './threadViewCache'

const HOST: ConnectHost = { id: 'one', label: 'Studio', hostname: 'studio.example', port: 443, secure: true, token: '', remember: false, lastConnectedAt: null }
const posts: string[] = []
let held: Array<() => void> = []

function signIn(name: string): void {
  const host = { ...HOST, token: `${name}-1`, username: name }
  persistWebSessionToken(host.token)
  useConnectHostStore.setState({ activeHost: host, hosts: [host], recovery: { kind: 'connected' } })
  noteSignedInAs(host.token, { username: name })
}
const settle = (): Promise<void> => new Promise((r) => setTimeout(r, 30))

beforeEach(async () => {
  ;(globalThis as { indexedDB: IDBFactory }).indexedDB = new IDBFactory()
  posts.length = 0
  held = []
  sessionStorage.clear()
  resetSignedInAsForTests()
  configureOutboxForTests({ autoTimers: false })
  resetOutboxForTests()
  await resetThreadViewCacheForTests({ keepDisk: true })
  vi.stubGlobal('fetch', async (input: RequestInfo | URL) => {
    const url = new URL(String(input))
    if (url.pathname === '/cli/slow' || url.pathname === '/cli/thread') await new Promise<void>((r) => held.push(r))
    if (url.pathname === '/cli/thread/post') posts.push(url.searchParams.get('token') ?? '')
    return new Response(JSON.stringify({ ok: true, id: 's1', seq: 1, conversation_id: 'c' }), { status: 200 })
  })
})
afterEach(() => vi.unstubAllGlobals())

it('queued behind other requests while B signs in: it waits, and goes when A is back', async () => {
  signIn('a')
  // Every connection to the server is taken: 4, and 2 more for Threads.
  const slow = ['slow', 'slow', 'slow', 'slow', 'thread', 'thread'].map((route) => daemonCliGet(primaryScope(), route, {}))
  const sent = postThreadCompose(primaryScope(), 'atlas', 'for A only', null, { pending: true })
  await settle()
  expect(held).toHaveLength(6)
  expect(posts).toEqual([])
  signIn('b')
  for (const free of held.splice(0)) free()
  expect(await sent).toMatchObject({ ok: false, kept: true })
  await Promise.allSettled(slow)
  expect(posts).toEqual([])
  expect((await readPendingSends()).map((r) => [r.text, r.login, r.state])).toEqual([['for A only', 'a', 'waiting']])
  signIn('a')
  await kickOutbox({ force: true })
  expect(posts).toEqual(['a-1'])
  expect(await readPendingSends()).toEqual([])
})
