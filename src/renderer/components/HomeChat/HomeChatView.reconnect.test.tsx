// @vitest-environment jsdom
//
// Home chat: the line drops while a conversation is open and comes back. What was written meanwhile is there, once each,
// without leaving the conversation.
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
vi.mock('@/lib/home-chat/events-socket', async (orig) => ({
  ...(await orig<typeof import('@/lib/home-chat/events-socket')>()),
  subscribeHomeChatEvents: () => () => undefined,
}))

import { useEffect } from 'react'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import HomeChatView from './HomeChatView'
import { applyHomeChatFrame, resetHomeChatForTests } from '@/stores/home-chat'
import { cachedHomeChat, resetHomeChatViewCacheForTests } from '@/lib/home-chat/chat'
import type { HomeChatTarget } from '@/lib/home-chat/address'
import {
  installChatLayout,
  stubChatFrames,
  uninstallChatLayout,
} from '@/test-utils/chat-layout'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const CHANNEL: HomeChatTarget = { kind: 'channel', hostKey: 'local', conv: '600', address: '600::local' }

function m(n: number): Record<string, unknown> {
  return { id: String(n), channel_id: '600', author_id: n % 2 ? '100' : '1', body: `b${n}`, seq: n, created_at: '2026-11-14T10:00:00Z', reactions: [] }
}
/** `gate`: the answer, as it was when asked, waits for it. `out`: no answer but an error. */
const server = { rows: [m(1), m(2)], asked: [] as unknown[], gate: null as Promise<void> | null, out: false, more: false }
const hello = (): Promise<void> => act(async () => applyHomeChatFrame('local', { type: 'hello', chat: 'live' }, Date.now()))
const frame = (f: object): Promise<void> => act(async () => applyHomeChatFrame('local', { conv: '600', ...f } as never, Date.now()))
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

it('the line comes back: what was written meanwhile is read, once each, and nothing else is read again', async () => {
  render(<HomeChatView target={CHANNEL} />)
  await screen.findByText('b2')
  server.rows.push(m(3), m(4), m(5))
  expect(screen.queryByText('b3')).toBeNull()
  // The socket opens again: the server's hello.
  await act(async () => applyHomeChatFrame('local', { type: 'hello', chat: 'live' }, Date.now()))
  await screen.findByText('b5')
  // One of them arrives live as well.
  await act(async () => applyHomeChatFrame('local', { type: 'message', conv: '600', message: m(5) }, Date.now()))
  await waitFor(() => expect(screen.getAllByText(/^b\d$/).map((e) => e.textContent)).toEqual(['b1', 'b2', 'b3', 'b4', 'b5']))
  expect(server.asked).toEqual([undefined, '2'])
})

it('a message sent while the line is down is no sign that everything before it was read', async () => {
  render(<HomeChatView target={CHANNEL} />)
  await screen.findByText('b2')
  server.rows.push(m(3), m(4))
  const input = screen.getByRole('textbox')
  await act(async () => {
    fireEvent.change(input, { target: { value: 'b5' } })
  })
  await act(async () => {
    fireEvent.keyDown(input, { key: 'Enter' })
  })
  await screen.findByText('b5')
  expect(shown()).toEqual(['b1', 'b2', 'b5'])
  await hello()
  await waitFor(() => expect(shown()).toEqual(['b1', 'b2', 'b3', 'b4', 'b5']))
})

it('nor is it when the conversation is left and opened again', async () => {
  const view = render(<HomeChatView target={CHANNEL} />)
  await screen.findByText('b2')
  server.rows.push(m(3), m(4))
  await frame({ type: 'message', message: m(4) })
  view.unmount()
  render(<HomeChatView target={CHANNEL} />)
  await waitFor(() => expect(shown()).toEqual(['b1', 'b2', 'b3', 'b4']))
})

it.each([['a few missed', 3], ['more than a page', 130]])('what happens while the read is out stands (%s): a message, one deleted, a reaction', async (_name, missed) => {
  render(<HomeChatView target={CHANNEL} />)
  await screen.findByText('b2')
  for (let n = 3; n < 3 + missed; n++) server.rows.push(m(n))
  const last = server.rows.length
  let go: () => void = () => {}
  server.gate = new Promise((r) => { go = r })
  await hello()
  // The answer is written; on its way these three pass it.
  await frame({ type: 'message', message: m(last + 1) })
  await frame({ type: 'deleted', id: String(last) })
  await frame({ type: 'reaction', msg: String(last - 1), emoji: '🎉', on: true, count: 4, member: '9', mine: false })
  await act(async () => { server.gate = null; go() })
  await screen.findByText(`b${last - 1}`)
  expect(shown()).toContain(`b${last + 1}`)
  expect(shown()).not.toContain(`b${last}`)
  expect(screen.getByText('🎉').closest('button')?.textContent).toContain('4')
})

it('the read after the line came back fails: the chat stays, and it is read again without anybody doing anything', async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true })
  render(<HomeChatView target={CHANNEL} />)
  await screen.findByText('b2')
  server.rows.push(m(3))
  server.out = true
  await hello()
  expect(shown()).toEqual(['b1', 'b2'])
  expect(screen.queryByTestId('home-chat-error')).toBeNull()
  server.out = false
  await act(async () => { await vi.advanceTimersByTimeAsync(5_000) })
  await waitFor(() => expect(shown()).toEqual(['b1', 'b2', 'b3']))
})

it('nothing was ever loaded: the error shows, and goes by itself with the first answer', async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true })
  server.out = true
  render(<HomeChatView target={CHANNEL} />)
  await screen.findByTestId('home-chat-error')
  server.out = false
  await act(async () => { await vi.advanceTimersByTimeAsync(5_000) })
  await waitFor(() => expect(shown()).toEqual(['b1', 'b2']))
  expect(screen.queryByTestId('home-chat-error')).toBeNull()
})

/** The server's hello in the very pass that opens `conv`: after the view's own effects, before it draws again. */
function Hello({ conv }: { conv: string }): null {
  useEffect(() => {
    if (conv === '700') applyHomeChatFrame('local', { type: 'hello', chat: 'live' }, Date.now())
  }, [conv])
  return null
}

it('the line back in the moment another conversation is opened: that one is read whole, not from where the other was', async () => {
  const at = (conv: string): React.JSX.Element => (
    <>
      <HomeChatView target={{ ...CHANNEL, conv, address: `${conv}::local` } as HomeChatTarget} />
      <Hello conv={conv} />
    </>
  )
  const view = render(at('600'))
  await screen.findByText('b2')
  h.get.mockClear()
  act(() => view.rerender(at('700')))
  const its = (): unknown[] => h.get.mock.calls.filter((c) => c[1] === 'home-chat/messages' && c[2]?.conv === '700').map((c) => c[2]?.after)
  await screen.findByText('b12')
  // Whole first, and the hello's own from where that one ended.
  await waitFor(() => expect(its()).toEqual([undefined, '12']))
})

it('another conversation is opened: the copy kept for it never holds the last one’s messages', async () => {
  const at = (conv: string): React.JSX.Element => <HomeChatView target={{ ...CHANNEL, conv, address: `${conv}::local` } as HomeChatTarget} />
  const view = render(at('600'))
  await screen.findByText('b2')
  let go: () => void = () => {}
  server.gate = new Promise((r) => { go = r })
  act(() => view.rerender(at('700')))
  expect(cachedHomeChat('local', '700')).toBeNull()
  expect(cachedHomeChat('local', '600')?.map((x) => x.id)).toEqual(['1', '2'])
  await act(async () => { server.gate = null; go() })
  await screen.findByText('b12')
  expect(cachedHomeChat('local', '700')?.map((x) => x.id)).toEqual(['11', '12'])
})
