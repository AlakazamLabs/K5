// @vitest-environment jsdom
// The automatic tries, with the timers on: what waits goes by itself after
// its backoff, whatever else is saved beside it, and the timer never spins.
import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

const env = vi.hoisted(() => ({ reachable: false, tries: [] as Array<{ at: number; text: string }>, posts: [] as string[] }))
vi.mock('@/lib/is-web', () => ({ isWebClient: () => true }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: async () => ({}),
  daemonCliPost: async (_s: unknown, route: string, body: { text: string }) => {
    if (route !== 'thread/post') throw new Error(`not mocked: ${route}`)
    env.tries.push({ at: Date.now(), text: body.text })
    if (!env.reachable) throw new TypeError('Failed to fetch')
    env.posts.push(body.text)
    return { ok: true, id: `s${env.posts.length}`, seq: env.posts.length, conversation_id: '' }
  },
}))

import { primaryScope } from '@/kessel/server-scope'
import { noteSignedInAs, resetSignedInAsForTests } from '@/lib/signed-in-as'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { persistWebSessionToken, webSessionMark } from '@/web/session-token'
import { postThreadCompose } from './overlayThread'
import { configureOutboxForTests, kickOutbox, loadOutbox, outboxBind, resetOutboxForTests } from './threadOutbox'
import { resetThreadViewCacheForTests, savePendingSend } from './threadViewCache'

const HOST: ConnectHost = { id: 'one', label: 'Studio', hostname: 'studio.example', port: 443, secure: true, token: 'a-1', username: 'a', remember: false, lastConnectedAt: null }
let timersSet = 0

/** A saved post of somebody else, on this Thread and bound as a view does. */
async function beside(login: string): Promise<void> {
  const id = 'e'.repeat(32)
  await savePendingSend({ clientMsgId: id, hostKey: 'studio.example', addr: 'atlas', text: 'not mine', body: { text: 'not mine', clientMsgId: id }, keyed: true, createdAtSec: 1, state: 'waiting', attempts: 1, login, v: 1 })
  resetOutboxForTests()
  await loadOutbox()
  outboxBind(primaryScope(), ['atlas'])
}
const send = (text: string, addr = 'atlas'): Promise<unknown> => postThreadCompose(primaryScope(), addr, text, null, { pending: true })
const pass = (ms: number): Promise<unknown> => vi.advanceTimersByTimeAsync(ms)

beforeEach(async () => {
  ;(globalThis as { indexedDB: IDBFactory }).indexedDB = new IDBFactory()
  Object.assign(env, { reachable: false, tries: [], posts: [] })
  sessionStorage.clear()
  resetSignedInAsForTests()
  configureOutboxForTests({ autoTimers: true, backoffBaseMs: 2_000 })
  resetOutboxForTests()
  await resetThreadViewCacheForTests({ keepDisk: true })
  persistWebSessionToken('a-1')
  noteSignedInAs('a-1', { username: 'a' })
  useConnectHostStore.setState({ activeHost: HOST, hosts: [HOST], recovery: { kind: 'connected' } })
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] })
  await loadOutbox()
  timersSet = 0
  const set = globalThis.setTimeout
  vi.spyOn(globalThis, 'setTimeout').mockImplementation(((fn: () => void, ms?: number) => {
    timersSet += 1
    return set(fn, ms)
  }) as typeof setTimeout)
})
afterEach(() => {
  resetOutboxForTests()
  vi.restoreAllMocks()
  vi.useRealTimers()
  configureOutboxForTests({ autoTimers: false })
})

it.each([
  ['a nameless entry', ''],
  ["another login's entry", 'b'],
])('beside %s, an own message goes by itself after its backoff', async (_name, login) => {
  await beside(login)
  await send('mine')
  expect(env.tries).toHaveLength(1)
  env.reachable = true
  await pass(1_900)
  expect(env.posts).toEqual([])
  await pass(200)
  expect(env.posts).toEqual(['mine'])
  expect(timersSet).toBeLessThan(10)
})

it('two own in one Thread, the first in its backoff: both go, in order, and the timer does not spin', async () => {
  await send('first')
  await send('second')
  const before = env.tries.length
  timersSet = 0
  await pass(1_000)
  // Nothing may go yet: nothing was tried, and hardly a timer was set.
  expect(env.tries).toHaveLength(before)
  expect(timersSet).toBeLessThan(3)
  env.reachable = true
  await pass(10_000)
  expect(env.posts).toEqual(['first', 'second'])
  expect(vi.getTimerCount()).toBe(0)
})

it('two Threads with different waits: the later one goes by itself after the first one went', async () => {
  await send('first')
  await pass(1_000)
  await send('other', 'nova')
  env.reachable = true
  await pass(1_100)
  expect(env.posts).toEqual(['first'])
  await pass(1_000)
  expect(env.posts).toEqual(['first', 'other'])
})

it('an own message no view has bound yet heads its own line only: another Thread goes by itself', async () => {
  // Its own: written by the session that is here. By the name alone it would
  // be offered as "Not sent", and leave at Retry.
  const id = 'd'.repeat(32)
  await savePendingSend({ clientMsgId: id, hostKey: 'studio.example', addr: 'nova', text: 'unbound', body: { text: 'unbound', clientMsgId: id }, keyed: true, createdAtSec: 1, state: 'waiting', attempts: 1, login: 'a', session: webSessionMark('a-1') ?? undefined, v: 1 })
  resetOutboxForTests()
  await loadOutbox()
  timersSet = 0
  await send('mine')
  env.reachable = true
  await pass(2_100)
  expect(env.posts).toEqual(['mine'])
  await pass(5 * 60_000)
  // It waits for its view, and sets no timer meanwhile.
  expect(env.posts).toEqual(['mine'])
  expect(timersSet).toBeLessThan(10)
  outboxBind(primaryScope(), ['nova'])
  await kickOutbox({ force: true })
  expect(env.posts).toEqual(['mine', 'unbound'])
})

it('the server is away for five minutes: tried again and again, less and less often, and sent when it is back', async () => {
  await beside('')
  await send('mine')
  timersSet = 0
  await pass(5 * 60_000)
  // 2, 4, 8, 16, 32 s, then once a minute.
  expect(env.tries.length).toBeGreaterThanOrEqual(8)
  expect(env.tries.length).toBeLessThanOrEqual(11)
  expect(timersSet).toBeLessThanOrEqual(3 * env.tries.length)
  expect(env.tries.every((t) => t.text === 'mine')).toBe(true)
  env.reachable = true
  await pass(60_000)
  expect(env.posts).toEqual(['mine'])
  expect(vi.getTimerCount()).toBe(0)
})

it("nothing own waits: no timer, whatever of somebody else's is saved", async () => {
  await beside('b')
  env.reachable = true
  await send('mine')
  expect(env.posts).toEqual(['mine'])
  await pass(1_000)
  expect(vi.getTimerCount()).toBe(0)
  timersSet = 0
  await pass(5 * 60_000)
  expect([env.tries.length, timersSet]).toEqual([1, 0])
})
