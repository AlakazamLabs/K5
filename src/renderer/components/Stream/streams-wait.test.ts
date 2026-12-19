// @vitest-environment jsdom
// The device's and the desktop's streams wait for an answer however long it takes: the one has no way back from a closed
// line by itself, the other three tries in all. (Everything else is closed and dialed again: lib/grid-dial-queue.ts.)
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@/lib/daemon-cli', async (real) => ({
  ...(await real<typeof import('@/lib/daemon-cli')>()),
  daemonCliPost: async () => ({ ticket: 't' }),
}))

import type { ServerScope } from '@/kessel/server-scope'
import { resetGridDialQueueForTests, UNANSWERED_MS } from '@/lib/grid-dial-queue'
import { fakeScope } from '@/test-utils/fake-scope'
import { LiveSocket } from '@/test-utils/live-socket'
import { wsDesktopStream } from '@/components/Desktop/desktop-stream'
import { wsSimStream } from '@/components/Mobile/sim-stream'

const scope = { ...fakeScope('box.test'), creds: async () => ({ host: 'box.test', port: 443, secure: true, token: 't' }) } as unknown as ServerScope
beforeEach(() => {
  vi.useFakeTimers()
  resetGridDialQueueForTests()
  LiveSocket.made = []
  vi.stubGlobal('WebSocket', LiveSocket)
})
afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

it.each([
  ['the device', (h: object) => wsSimStream({ scope, workspace: '/w', fps: 30, handlers: h } as never)],
  ['the desktop', (h: object) => wsDesktopStream({ scope, decode: {}, window: 4, handlers: h } as never)],
])('%s: a slow answer still opens it', async (_name, dial) => {
  const conn: string[] = []
  const stream = dial({ onConn: (s: string) => void conn.push(s), onServer: () => {}, onFrame: () => {} })
  await vi.advanceTimersByTimeAsync(0)
  expect(LiveSocket.made).toHaveLength(1)
  await vi.advanceTimersByTimeAsync(UNANSWERED_MS.at(-1)! * 4)
  expect(conn).toEqual(['connecting'])
  LiveSocket.made[0].open()
  expect(conn).toEqual(['connecting', 'open'])
  stream.close()
  expect(LiveSocket.made[0].readyState).toBe(2)
})
