// @vitest-environment jsdom
// Home chat's line when the network is back or the computer wakes: no pause is waited out; a line that is open stays,
// but for one to a server elsewhere after a real sleep.
import { afterEach, expect, it, vi } from 'vitest'
import { backOnline, REMAKE_FROM_MS, REMAKE_WITHIN_MS } from '@/lib/back-online'
import { openQueuedWebSocket, resetGridDialQueueForTests } from '@/lib/grid-dial-queue'
import { dialOrderChanged } from '@/lib/dial-order'
import { LiveSocket } from '@/test-utils/live-socket'
import type { ServerScope } from '@/kessel/server-scope'
import { subscribeHomeChatEvents } from './events-socket'

const scope = { hostKey: 'far', isRemote: true, wsBase: async () => 'wss://far', creds: async () => ({ token: 't' }) } as unknown as ServerScope
const turn = async (): Promise<void> => { for (let i = 0; i < 10; i++) await Promise.resolve() }

it('a line that waits for its next try is made now; one that is open stays', async () => {
  LiveSocket.made = []
  const timers = new Map<number, () => void>()
  let n = 0
  const link: boolean[] = []
  const stop = subscribeHomeChatEvents(scope, vi.fn(), (up) => void link.push(up), {
    open: (url) => new LiveSocket(url) as unknown as WebSocket,
    setTimer: (fn) => (timers.set(++n, fn), n),
    clearTimer: (t) => void timers.delete(t as number),
  })
  await turn()
  LiveSocket.made[0].refuse()
  expect(timers.size).toBe(1)
  backOnline()
  await turn()
  expect([LiveSocket.made.length, timers.size]).toEqual([2, 0])
  LiveSocket.made[1].open()
  backOnline()
  await turn()
  expect(LiveSocket.made.map((l) => l.readyState)).toEqual([3, 1])
  expect(link).toEqual([true])
  LiveSocket.made[1].refuse()
  stop()
  backOnline()
  await turn()
  expect(LiveSocket.made).toHaveLength(2)
})

afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
})
const fakeClocks = (): unknown => vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date', 'performance'] })
/** In the real queue, with a socket that closes as a browser's does. */
const listen = (remote: boolean, background?: () => boolean): { link: boolean[]; stop: () => void } => {
  fakeClocks()
  resetGridDialQueueForTests()
  LiveSocket.made = []
  vi.stubGlobal('WebSocket', LiveSocket)
  const link: boolean[] = []
  return { link, stop: subscribeHomeChatEvents({ ...scope, isRemote: remote } as ServerScope, vi.fn(), (up) => void link.push(up), undefined, background) }
}
const after = (ms: number): Promise<unknown> => vi.advanceTimersByTimeAsync(ms)
const states = (): number[] => LiveSocket.made.map((l) => l.readyState)

it('after a real sleep an open line elsewhere is made anew, and its chats hear that it was gone; this computer’s own stays', async () => {
  for (const remote of [true, false]) {
    const { link, stop } = listen(remote)
    await after(0)
    LiveSocket.made[0].open()
    backOnline(true)
    await after(10)
    expect(states()).toEqual(remote ? [3, 0] : [1])
    if (remote) LiveSocket.made[1].open()
    expect(link).toEqual(remote ? [true, false, true] : [true])
    stop()
    await after(120_000)
    expect(LiveSocket.made).toHaveLength(remote ? 2 : 1)
  }
})

it('none of its conversations is on screen: after a few seconds', async () => {
  const { stop } = listen(true, () => true)
  await after(0)
  LiveSocket.made[0].open()
  backOnline(true)
  await after(REMAKE_FROM_MS - 10)
  expect(states()).toEqual([1])
  await after(REMAKE_WITHIN_MS)
  expect(states()).toEqual([3, 0])
  stop()
})

it('online again while a try hangs, after many that failed: the next one is now, not after the long pause', async () => {
  const { stop } = listen(true)
  await after(0)
  /** Until one is being made. */
  const trying = async (): Promise<void> => { for (let i = 0; i < 200 && LiveSocket.made.at(-1)!.readyState !== 0; i++) await after(500) }
  for (let i = 0; i < 5; i++) {
    await trying()
    LiveSocket.made.at(-1)!.refuse()
  }
  await trying()
  expect(LiveSocket.made).toHaveLength(6)
  backOnline()
  await after(100)
  expect([LiveSocket.made.length, LiveSocket.made.at(-1)!.readyState]).toEqual([7, 0])
  stop()
})

it('online again while the server’s address is still being asked for: nobody waits for that answer', async () => {
  fakeClocks()
  resetGridDialQueueForTests()
  LiveSocket.made = []
  vi.stubGlobal('WebSocket', LiveSocket)
  let hangs = true
  const slow = { ...scope, creds: () => (hangs ? new Promise(() => {}) : Promise.resolve({ token: 't' })) } as unknown as ServerScope
  const stop = subscribeHomeChatEvents(slow, vi.fn())
  await after(0)
  hangs = false
  backOnline()
  await after(0)
  expect(states()).toEqual([0])
  stop()
})

it('none of its conversations is on screen: its line waits for what is, and goes as one of them opens', async () => {
  let shown = false
  const { stop } = listen(true, () => !shown)
  stop()
  resetGridDialQueueForTests()
  LiveSocket.made = []
  const kept = { signal: new AbortController().signal }
  void openQueuedWebSocket(scope, 'a chat on screen', kept)
  await after(0)
  const end = subscribeHomeChatEvents(scope, vi.fn(), undefined, undefined, () => !shown)
  await after(0)
  expect(LiveSocket.made.map((l) => l.url)).toEqual(['a chat on screen'])
  shown = true
  dialOrderChanged()
  await after(0)
  expect(LiveSocket.made).toHaveLength(2)
  end()
})
