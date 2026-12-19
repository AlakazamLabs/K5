// @vitest-environment jsdom
//
// Home chat, the conversation and its real line: the very first handshake is never answered, the second one opens. What
// was written in between is there, once each.
import { afterAll, afterEach, beforeAll, beforeEach, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))

const h = vi.hoisted(() => ({
  get: vi.fn(async (_s: unknown, _r: string, _p?: Record<string, unknown>): Promise<unknown> => ({})),
  post: vi.fn(async (_s: unknown, _r: string, _b?: unknown): Promise<unknown> => ({ ok: true })),
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: (s: unknown, r: string, p?: Record<string, unknown>) => h.get(s, r, p),
  daemonCliPost: (s: unknown, r: string, b?: unknown) => h.post(s, r, b),
  withHostCliSlot: async <T,>(_s: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))
vi.mock('@/kessel/daemon-ws', async (orig) => ({
  ...(await orig<typeof import('@/kessel/daemon-ws')>()),
  getDaemonWs: async () => ({ host: '127.0.0.1', port: 1, token: 't', secure: false }),
  resolveWindowHostCreds: async () => ({ host: '127.0.0.1', port: 1, token: 't', secure: false }),
}))

import { act, cleanup, render, screen, waitFor } from '@testing-library/react'
import HomeChatView from './HomeChatView'
import { resetHomeChatForTests } from '@/stores/home-chat'
import { resetHomeChatViewCacheForTests } from '@/lib/home-chat/chat'
import type { HomeChatTarget } from '@/lib/home-chat/address'
import {
  installChatLayout,
  stubChatFrames,
  uninstallChatLayout,
} from '@/test-utils/chat-layout'

import { resetGridDialQueueForTests, UNANSWERED_MS } from '@/lib/grid-dial-queue'
import { LiveSocket } from '@/test-utils/live-socket'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const CHANNEL: HomeChatTarget = { kind: 'channel', hostKey: 'local', conv: '600', address: '600::local' }

function m(n: number): Record<string, unknown> {
  return { id: String(n), channel_id: '600', author_id: n % 2 ? '100' : '1', body: `b${n}`, seq: n, created_at: '2026-11-14T10:00:00Z', reactions: [] }
}
/** `gate`: the answer, as it was when asked, waits for it. `out`: no answer but an error. */
const server = { rows: [m(1), m(2)], asked: [] as unknown[], gate: null as Promise<void> | null, out: false, more: false }
const shown = (): (string | null)[] => screen.queryAllByText(/^b\d+$/).map((e) => e.textContent)

beforeAll(() => installChatLayout({ view: 900, rowPx: (key) => 30 + (Number(key) % 4) * 5 }))
afterAll(uninstallChatLayout)

beforeEach(() => {
  resetHomeChatForTests()
  resetHomeChatViewCacheForTests()
  stubChatFrames()
  server.rows = [m(1), m(2)]
  Object.assign(server, { asked: [], gate: null, out: false, more: false })
  h.get.mockReset()
  h.post.mockReset()
  h.get.mockImplementation(async (_s, route, p) => {
    switch (route) {
      case 'home-chat/status':
        return { ok: true, on: true, reason: null, flags: {} }
      case 'home-chat/summary':
        return { ok: true, chat: 'live', convs: [] }
      case 'home-chat/people':
        return { ok: true, me: { ext: 'k2:connect:me', memberId: '1' }, people: [] }
      case 'home-chat/channels/members':
        return { ok: true, conv: '600', slug: 'c-0123456789', state: 'active', name: 'design', open: true, creator: 'k2:connect:me', people: [], agents: [] }
      case 'home-chat/messages':
        {
          server.asked.push(p?.after)
          if (server.out) throw new Error('no line')
          const after = (p?.conv === '700' ? [m(11), m(12)] : server.rows).filter((r) => Number(r.id) > Number(p?.after ?? 0))
          const answer = { ok: true, conv: '600', page: { items: after.slice(p?.after ? 0 : -Number(p?.limit)).slice(0, Number(p?.limit)), has_more: server.more } }
          if (server.gate) await server.gate
          return answer
        }
      default:
        throw new Error(`unexpected GET ${route}`)
    }
  })
  h.post.mockImplementation(async (_s, route, b) => {
    if (route !== 'home-chat/send') return { ok: true }
    const row = { ...m(server.rows.length + 1), author_id: '1', body: (b as { text: string }).text }
    server.rows.push(row)
    return { message: row }
  })
})

afterEach(() => {
  cleanup()
  resetHomeChatForTests()
  vi.unstubAllGlobals()
  vi.useRealTimers()
})

it('the first handshake hangs, the second opens: the three written in between are there, once each', async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true })
  resetGridDialQueueForTests()
  LiveSocket.made = []
  vi.stubGlobal('WebSocket', LiveSocket)
  const lines = (): LiveSocket[] => LiveSocket.made.filter((l) => l.url.includes('/cli/home-chat/events'))
  render(<HomeChatView target={CHANNEL} />)
  await screen.findByText('b2')
  await waitFor(() => expect(lines()).toHaveLength(1))
  server.rows.push(m(3), m(4), m(5))
  await act(async () => { await vi.advanceTimersByTimeAsync(UNANSWERED_MS[0] + 3_000) })
  expect(lines().map((l) => l.readyState)).toEqual([3, 0])
  expect(shown()).toEqual(['b1', 'b2'])
  await act(async () => {
    const line = lines()[1]
    line.open()
    ;(line as unknown as WebSocket).onmessage?.({ data: JSON.stringify({ type: 'hello', chat: 'live', calls: [] }) } as MessageEvent)
  })
  await waitFor(() => expect(shown()).toEqual(['b1', 'b2', 'b3', 'b4', 'b5']))
})
