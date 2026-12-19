// @vitest-environment jsdom
// Home chat's line when the computer wakes: no pause is waited out, and a line that is open stays.
import { expect, it, vi } from 'vitest'
import { backOnline } from '@/lib/back-online'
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
