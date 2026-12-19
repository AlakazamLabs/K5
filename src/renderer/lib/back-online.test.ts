// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { onBackOnline, watchBackOnline } from './back-online'

let visible = true
let told = 0
let stops: (() => void)[]
const see = (v: boolean): void => {
  visible = v
  document.dispatchEvent(new Event('visibilitychange'))
}
/** The computer sleeps: the clock on the wall goes on, the timers don't. */
const sleep = (ms: number): void => void vi.setSystemTime(Date.now() + ms)
beforeEach(() => {
  vi.useFakeTimers()
  visible = true
  told = 0
  vi.spyOn(document, 'visibilityState', 'get').mockImplementation(() => (visible ? 'visible' : 'hidden'))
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

it('a hidden window’s late beats are no sleep until it is seen again, and then once', () => {
  see(false)
  for (let i = 0; i < 10; i++) { sleep(120_000); vi.advanceTimersByTime(5_000) }
  expect(told).toBe(0)
  see(true)
  expect(told).toBe(1)
  see(false)
  vi.advanceTimersByTime(20_000)
  see(true)
  expect(told).toBe(1)
})
