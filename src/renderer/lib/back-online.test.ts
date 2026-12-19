// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { onBackOnline, watchBackOnline } from './back-online'

let told = 0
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
  vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'Date', 'performance'] })
  told = 0
  stops = [onBackOnline(() => { told++ }), watchBackOnline()]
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
