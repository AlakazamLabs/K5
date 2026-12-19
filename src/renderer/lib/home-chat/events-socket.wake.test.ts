// @vitest-environment jsdom
// Home chat's line when the computer wakes: the old one is dead though nobody said so, and no pause is waited out.
import { expect, it, vi } from 'vitest'
import { backOnline } from '@/lib/back-online'
import { LiveSocket } from '@/test-utils/live-socket'
import type { ServerScope } from '@/kessel/server-scope'
import { subscribeHomeChatEvents } from './events-socket'

const scope = { hostKey: 'far', wsBase: async () => 'wss://far', creds: async () => ({ token: 't' }) } as unknown as ServerScope
const turn = async (): Promise<void> => { for (let i = 0; i < 10; i++) await Promise.resolve() }

it('a line that looks open is made again, and so is one that waits for its next try', async () => {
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
  LiveSocket.made[0].open()
  expect(link).toEqual([true])
  backOnline()
  await turn()
  expect(LiveSocket.made.map((s) => s.readyState)).toEqual([3, 0])
  expect(link).toEqual([true, false])
  LiveSocket.made[1].refuse()
  expect(timers.size).toBe(1)
  backOnline()
  await turn()
  expect([LiveSocket.made.length, timers.size]).toEqual([3, 0])
  // One being made (the queue sees to it) is not made twice.
  stop()
  backOnline()
  await turn()
  expect(LiveSocket.made).toHaveLength(3)
})
