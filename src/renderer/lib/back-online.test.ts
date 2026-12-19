// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { backOnline, onBackOnline, remakeAfterSleep, REMAKE_FROM_MS, REMAKE_WITHIN_MS, watchBackOnline } from './back-online'
import { dialOrderChanged } from './dial-order'

let told = 0
/** What each was told: that the computer really slept, or not. */
let slept: boolean[]
let stops: (() => void)[]
/** The computer sleeps: the clock on the wall goes on; the timers and the other clock don't. */
const sleep = (ms: number): void => void vi.setSystemTime(Date.now() + ms)
/** The window's timers are held back (hidden, another app in front, a busy computer): both clocks go on. */
const throttled = (ms: number): void => {
  const at = performance.now() + ms
  vi.setSystemTime(Date.now() + ms)
  vi.spyOn(performance, 'now').mockReturnValue(at)
}
beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date', 'performance'] })
  told = 0
  slept = []
  stops = [onBackOnline((did) => { told++; slept.push(did) }), watchBackOnline()]
})
afterEach(() => {
  stops.forEach((s) => s())
  vi.restoreAllMocks()
  vi.useRealTimers()
})

it('online again, and woken up: told once each', () => {
  vi.advanceTimersByTime(600_000)
  expect(told).toBe(0)
  window.dispatchEvent(new Event('online'))
  expect(told).toBe(1)
  sleep(3_600_000)
  vi.advanceTimersByTime(5_000)
  expect(told).toBe(2)
  vi.advanceTimersByTime(600_000)
  expect(told).toBe(2)
  expect(slept).toEqual([false, true])
})

it('online again before anything else said that the computer slept: it did, and that is told once', () => {
  sleep(3_600_000)
  window.dispatchEvent(new Event('online'))
  document.dispatchEvent(new Event('visibilitychange'))
  vi.advanceTimersByTime(10_000)
  expect(slept).toEqual([true])
})

it('a long while behind another app, and the way back: no sleep, nobody is told', () => {
  throttled(600_000)
  document.dispatchEvent(new Event('visibilitychange'))
  expect(told).toBe(0)
})

it('woken up: told as soon as the window is seen, not only at the next beat', () => {
  sleep(600_000)
  document.dispatchEvent(new Event('visibilitychange'))
  expect(told).toBe(1)
})

describe('an open line after a real sleep', () => {
  let line: { readyState: number } | null
  let shown: boolean
  let remade: number
  beforeEach(() => {
    line = { readyState: 1 }
    shown = true
    remade = 0
    stops.push(remakeAfterSleep({ line: () => line as WebSocket | null, background: () => !shown, remake: () => { remade++; line = { readyState: 0 } } }))
  })

  it('on screen: made anew at once; not when only the network was away', () => {
    backOnline()
    vi.advanceTimersByTime(60_000)
    expect(remade).toBe(0)
    backOnline(true)
    expect(remade).toBe(1)
  })

  it('not on screen: within a few seconds, not at once', () => {
    shown = false
    backOnline(true)
    vi.advanceTimersByTime(REMAKE_FROM_MS - 1)
    expect(remade).toBe(0)
    vi.advanceTimersByTime(REMAKE_WITHIN_MS)
    expect(remade).toBe(1)
  })

  it('comes on screen meanwhile: then', () => {
    shown = false
    backOnline(true)
    shown = true
    dialOrderChanged()
    expect(remade).toBe(1)
    vi.advanceTimersByTime(60_000)
    expect(remade).toBe(1)
  })

  it('made anew meanwhile for another reason, or its owner went: left alone', () => {
    shown = false
    backOnline(true)
    line = { readyState: 1 }
    vi.advanceTimersByTime(60_000)
    backOnline(true)
    stops.pop()!()
    vi.advanceTimersByTime(60_000)
    expect(remade).toBe(0)
  })

  it('still being made: that is the queue’s to give up', () => {
    line = { readyState: 0 }
    backOnline(true)
    vi.advanceTimersByTime(60_000)
    expect(remade).toBe(0)
  })
})
