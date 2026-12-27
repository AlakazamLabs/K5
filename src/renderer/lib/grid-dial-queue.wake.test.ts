// Whoever waits in the dial queue is always woken: every place comes back however a dial ends, and a pause after
// failures ends for all who wait for it. Two reads of the clock are never the same moment, so the clock here moves on
// with every read (`step`).
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { BACKOFF_MS, dialNow, gridDialBackoffRemainingMs, gridDialInflightForTests, LOOK_AGAIN_MS, noteGridDialFailure, openQueuedGridWebSocket, openQueuedWebSocket, resetGridDialQueueForTests, UNANSWERED_MS } from './grid-dial-queue'
import { dialOrderChanged } from './dial-order'
import { LiveSocket } from '@/test-utils/live-socket'
import type { ServerScope } from '@/kessel/server-scope'

const far = { hostKey: 'far', isRemote: true } as unknown as ServerScope
const kept = { signal: new AbortController().signal }
const real = globalThis.WebSocket
const urls = (): string[] => LiveSocket.made.map((s) => s.url)
const pass = (ms: number): Promise<unknown> => vi.advanceTimersByTimeAsync(ms)
let step = 0

beforeEach(() => {
  resetGridDialQueueForTests()
  LiveSocket.made = []
  globalThis.WebSocket = LiveSocket as unknown as typeof WebSocket
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date', 'performance'] })
  const now = performance.now.bind(performance)
  let read = 0
  step = 0
  vi.spyOn(performance, 'now').mockImplementation(() => now() + step * read++)
})
afterEach(() => {
  vi.restoreAllMocks()
  vi.useRealTimers()
  globalThis.WebSocket = real
})

describe('a pause after failures', () => {
  it.each([0.001, 0.01, 0.1, 0.4])('ends for everybody who waits, also when it ends while the queue is looked at (%d ms a read)', async (ms) => {
    // Many ends, so that one falls between two reads.
    for (let i = 0; i < 40; i++) {
      resetGridDialQueueForTests()
      LiveSocket.made = []
      for (let n = 0; n < 3; n++) noteGridDialFailure(far)
      step = ms
      void openQueuedWebSocket(far, 'one', kept)
      void openQueuedWebSocket(far, 'two', kept)
      // Off the whole millisecond, as a real clock is.
      await pass(BACKOFF_MS + 2)
      expect(urls(), `round ${i}`).toEqual(['one', 'two'])
      step = 0
      for (const s of LiveSocket.made) s.open()
    }
  })

  it('is waited for to its end when it is looked at a moment before: what comes on screen, or a timer that is early', async () => {
    for (let n = 0; n < 3; n++) noteGridDialFailure(far)
    void openQueuedWebSocket(far, 'one', kept)
    await pass(0)
    const end = performance.now() + gridDialBackoffRemainingMs(far)
    // The look begins just before the end, and is over just after it.
    let at = end - 0.01
    const reads = vi.spyOn(performance, 'now').mockImplementation(() => (at += 0.006))
    dialOrderChanged()
    reads.mockImplementation(() => end + 1)
    await pass(2)
    expect(urls()).toEqual(['one'])
  })

  it('"Retry now" ends it at once', async () => {
    for (let n = 0; n < 3; n++) noteGridDialFailure(far)
    void openQueuedWebSocket(far, 'one', kept)
    await pass(100)
    expect(urls()).toEqual([])
    dialNow(far)
    await pass(0)
    expect(urls()).toEqual(['one'])
  })

  it('whoever waits is looked at again soon, whatever nobody told the queue', async () => {
    let background = true
    for (let n = 0; n < 3; n++) noteGridDialFailure(far, undefined, true)
    void openQueuedWebSocket(far, 'one', { ...kept, background: () => background })
    await pass(10)
    background = false
    await pass(LOOK_AGAIN_MS)
    expect(urls()).toEqual(['one'])
  })
})

describe('a place comes back', () => {
  const [last] = UNANSWERED_MS.slice(-1)
  const socket = (): LiveSocket => LiveSocket.made[0]!
  it.each<[string, (gone: AbortController) => void | Promise<unknown>]>([
    ['it opens', () => socket().open()],
    ['it is refused', () => socket().refuse()],
    ['its owner closes it while it connects', () => socket().close()],
    ['its owner takes the dial back', (gone) => gone.abort()],
    ['nobody answers', () => pass(last + 1_000)],
  ])('%s', async (_, end) => {
    for (const dial of [openQueuedWebSocket, openQueuedGridWebSocket]) {
      resetGridDialQueueForTests()
      LiveSocket.made = []
      const gone = new AbortController()
      dial(far, 'first', { signal: gone.signal }).catch(() => undefined)
      await pass(0)
      expect(gridDialInflightForTests(far)).toBe(1)
      await end(gone)
      await pass(HANDS_OFF)
      expect(gridDialInflightForTests(far), dial.name).toBe(0)
    }
  })

  it.each([openQueuedWebSocket, openQueuedGridWebSocket])('the browser makes no socket ($name)', async (dial) => {
    globalThis.WebSocket = class { constructor() { throw new Error('Insufficient resources') } } as unknown as typeof WebSocket
    await expect(dial(far, 'first', kept)).rejects.toThrow('grid-dial-failed')
    expect(gridDialInflightForTests(far)).toBe(0)
  })

  it('what a caller does before its dial throws', async () => {
    void openQueuedGridWebSocket(far, 'first', { ...kept, beforeDial: () => { throw new Error('no') } })
    await pass(0)
    socket().open()
    await pass(0)
    expect(gridDialInflightForTests(far)).toBe(0)
  })

  it('a dial taken back in the same moment as it gets its place', async () => {
    const gone = new AbortController()
    void openQueuedWebSocket(far, 'a', kept)
    void openQueuedWebSocket(far, 'b', kept)
    const third = openQueuedWebSocket(far, 'c', { signal: gone.signal }).catch((e: Error) => e.message)
    await pass(0)
    LiveSocket.made[0]!.open()
    gone.abort()
    LiveSocket.made[1]!.open()
    expect(await third).toBe('grid-dial-aborted')
    expect(gridDialInflightForTests(far)).toBe(0)
  })
})
/** A grid dial that ends some other way than by opening is given up by its own limit. */
const HANDS_OFF = 5_000
