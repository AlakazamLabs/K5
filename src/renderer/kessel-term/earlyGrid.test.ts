// @vitest-environment jsdom
// The head start's socket by itself (earlyGrid.ts), in the real queue: it goes to one dial only, and it keeps nothing.
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

vi.mock('@/kessel/daemon-ws', async (real) => ({
  ...(await real<typeof import('@/kessel/daemon-ws')>()),
  getDaemonWs: async () => ({ host: 'far', port: 1, token: 't', secure: true }),
  daemonWsBase: () => 'wss://far',
}))

import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { backOnline } from '@/lib/back-online'
import { resetGridDialQueueForTests } from '@/lib/grid-dial-queue'
import { LiveSocket } from '@/test-utils/live-socket'
import { openEarlyGrid } from './earlyGrid'

const far = Object.create(primaryScope(), { isRemote: { value: true }, hostKey: { value: 'far' } }) as ServerScope
const turn = async (): Promise<void> => { for (let i = 0; i < 12; i++) await Promise.resolve() }
const first = (): WebSocket => LiveSocket.made[0] as unknown as WebSocket
const say = (data: string): void => void first().onmessage?.({ data } as MessageEvent)
let over = 0
const early = (): ReturnType<typeof openEarlyGrid> => openEarlyGrid(far, 's1', () => false, () => { over++ })
const dial = (): AbortController => new AbortController()

beforeEach(() => {
  resetGridDialQueueForTests()
  LiveSocket.made = []
  over = 0
  vi.stubGlobal('WebSocket', LiveSocket)
})
afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

const handlers = (): unknown[] => [first().onmessage, first().onerror, first().onclose]

it('a dial that was taken back while it connects leaves it, whole, to the next one', async () => {
  const e = early()
  await turn()
  const [gone, next] = [dial(), dial()]
  const one = e.take('s1', gone.signal)
  gone.abort()
  const two = e.take('s1', next.signal)
  LiveSocket.made[0].open()
  expect(await one).toBeNull()
  expect((await two)?.ws).toBe(LiveSocket.made[0])
  expect([LiveSocket.made[0].readyState, over]).toEqual([1, 1])
})

it('two dials ask at once: one gets it, the other dials for itself', async () => {
  const e = early()
  await turn()
  const asked = [e.take('s1', dial().signal), e.take('s1', dial().signal)]
  LiveSocket.made[0].open()
  expect((await Promise.all(asked)).map((r) => r !== null)).toEqual([true, false])
  expect(await e.take('s1', dial().signal)).toBeNull()
  e.drop()
  expect(LiveSocket.made[0].readyState).toBe(1)
})

it('handed over: what came is handed over with it, its handlers are gone', async () => {
  const e = early()
  await turn()
  LiveSocket.made[0].open()
  await turn()
  say('one')
  say('two')
  const got = await e.take('s1', dial().signal)
  expect(got?.frames.map((f) => f.data)).toEqual(['one', 'two'])
  expect(handlers()).toEqual([null, null, null])
})

it('a title that holds the words of an ending is no ending; an ending is', async () => {
  const e = early()
  await turn()
  LiveSocket.made[0].open()
  await turn()
  say(JSON.stringify({ event: 'title', payload: '{"event":"error"} {"event": "child_exit"}' }))
  say('{"event":"title","payload":{"event":"error"}}')
  expect(over).toBe(0)
  say('{"event":"child_exit","payload":{}}')
  expect([over, LiveSocket.made[0].readyState]).toEqual([1, 2])
  expect(await e.take('s1', dial().signal)).toBeNull()
})

it('the computer slept: the line may be dead, and it goes; not when only the network was away', async () => {
  for (const open of [true, false]) {
    LiveSocket.made = []
    over = 0
    const e = early()
    await turn()
    if (open) LiveSocket.made[0].open()
    await turn()
    backOnline(false)
    // One that still connects is given up by the queue then, as any other.
    if (open) expect(over).toBe(0)
    backOnline(true)
    await turn()
    expect([over, LiveSocket.made[0].readyState]).toEqual([1, 2])
    expect(await e.take('s1', dial().signal)).toBeNull()
  }
})

it('too long: gone', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  early()
  await turn()
  LiveSocket.made[0].open()
  await turn()
  vi.advanceTimersByTime(8_000)
  expect([over, LiveSocket.made[0].readyState]).toEqual([1, 2])
})
