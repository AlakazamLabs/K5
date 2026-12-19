// @vitest-environment jsdom
// Chatter on screen while its line dies, dropped or never answered: it is dialed again, and what was written meanwhile
// is there, once each.
import { act, cleanup, renderHook, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { LiveSocket } from '@/test-utils/live-socket'
import type { ServerScope } from '@/kessel/server-scope'

const server = vi.hoisted(() => ({ rows: [] as { collection: string; seq: number; id: string; doc: object }[], out: false, more: false, gate: null as Promise<void> | null }))
vi.mock('@/kessel/daemon-ws', async (real) => ({
  ...(await real<typeof import('@/kessel/daemon-ws')>()),
  getDaemonWs: async () => ({ host: 'far', port: 1, token: 't', secure: true }),
  daemonWsBase: () => 'wss://far',
}))
vi.mock('@/lib/daemon-cli', async (real) => ({
  ...(await real<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: async () => {
    if (server.out) throw new Error('no line')
    const answer = { conversation_id: 'c1', items: [...server.rows], has_more: server.more }
    if (server.gate) await server.gate
    return answer
  },
}))

import { backOnline } from '@/lib/back-online'
import { primaryScope } from '@/kessel/server-scope'
import { resetGridDialQueueForTests, UNANSWERED_MS } from '@/lib/grid-dial-queue'
import { useOverlayChatter } from './useOverlayChatter'

const far = Object.create(primaryScope(), { isRemote: { value: true }, hostKey: { value: 'far' } }) as ServerScope
const write = (n: number): void => void server.rows.push({ collection: 'chatter', seq: n, id: `m${n}`, doc: { id: `m${n}`, kind: 'chatter', from: 'k', body: `m${n}` } })
const real = globalThis.WebSocket
beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true, toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date', 'performance'] })
  resetGridDialQueueForTests()
  LiveSocket.made = []
  globalThis.WebSocket = LiveSocket as unknown as typeof WebSocket
  server.rows = []
  server.out = server.more = false
  server.gate = null
  write(1)
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
  globalThis.WebSocket = real
})

const later = (ms: number): Promise<void> => act(async () => { await vi.advanceTimersByTimeAsync(ms) })

it.each(['dropped', 'never answered'])('%s: dialed again, and the three written meanwhile are there', async (how) => {
  const view = renderHook(() => useOverlayChatter({ scope: far, addr: 'a', conversationId: 'c1', enabled: true }))
  const ids = (): string[] => view.result.current.items.map((i) => i.id)
  await waitFor(() => expect(LiveSocket.made).toHaveLength(1))
  if (how === 'dropped') {
    act(() => LiveSocket.made[0].open())
    server.out = true
    act(() => LiveSocket.made[0].refuse())
  }
  for (const n of [2, 3, 4]) write(n)
  await later(UNANSWERED_MS[0] + 1000)
  // Out of reach is no reason to show an error over what is there, or to stop trying.
  expect([ids()[0], view.result.current.loading]).toEqual(['m1', false])
  server.out = false
  await later(6000)
  act(() => LiveSocket.made.at(-1)!.open())
  expect(LiveSocket.made.length).toBeGreaterThan(1)
  await waitFor(() => expect(ids()).toEqual(['m1', 'm2', 'm3', 'm4']))
  expect(view.result.current.error).toBeNull()
})

it('what is written between the read and the line coming up is there too', async () => {
  const view = renderHook(() => useOverlayChatter({ scope: far, addr: 'a', conversationId: 'c1', enabled: true }))
  await waitFor(() => expect(LiveSocket.made).toHaveLength(1))
  write(2)
  act(() => LiveSocket.made[0].open())
  await waitFor(() => expect(view.result.current.items.map((i) => i.id)).toEqual(['m1', 'm2']))
})

it('more missed than a page holds: the newest page, with the rest to load, and no hole in the middle', async () => {
  const view = renderHook(() => useOverlayChatter({ scope: far, addr: 'a', conversationId: 'c1', enabled: true }))
  await waitFor(() => expect(LiveSocket.made).toHaveLength(1))
  act(() => LiveSocket.made[0].open())
  act(() => LiveSocket.made[0].refuse())
  server.rows = []
  for (const n of [50, 51]) write(n)
  server.more = true
  await later(6000)
  await waitFor(() => expect(view.result.current.items.map((i) => i.id)).toEqual(['m50', 'm51']))
  expect(view.result.current.hasMore).toBe(true)
})

it('another agent picked while the line is down: its rows alone', async () => {
  const view = renderHook(({ addr }) => useOverlayChatter({ scope: far, addr, conversationId: 'c1', enabled: true }), { initialProps: { addr: 'a' } })
  await waitFor(() => expect(LiveSocket.made).toHaveLength(1))
  act(() => LiveSocket.made[0].open())
  act(() => LiveSocket.made[0].refuse())
  server.rows = []
  write(7)
  view.rerender({ addr: 'b' })
  await waitFor(() => expect(view.result.current.items.map((i) => i.id)).toEqual(['m7']))
})

it('gone for good: nothing is dialed any more', async () => {
  const view = renderHook(() => useOverlayChatter({ scope: far, addr: 'a', conversationId: 'c1', enabled: true }))
  await waitFor(() => expect(LiveSocket.made).toHaveLength(1))
  act(() => LiveSocket.made[0].open())
  act(() => LiveSocket.made[0].refuse())
  view.unmount()
  await later(60_000)
  expect(LiveSocket.made).toHaveLength(1)
})

const open = (n = -1): void => act(() => LiveSocket.made.at(n)!.open())
const say = (n: number, body = `m${n}`): void => act(() => {
  const at = LiveSocket.made.at(-1) as unknown as { onmessage: ((e: { data: string }) => void) | null }
  at.onmessage?.({ data: JSON.stringify({ collection: 'chatter', seq: n, id: `m${n}`, doc: { id: `m${n}`, kind: 'chatter', from: 'k', body } }) })
})

it('what arrives live while the read is out is kept, also when the read starts the list over', async () => {
  const view = renderHook(() => useOverlayChatter({ scope: far, addr: 'a', conversationId: 'c1', enabled: true }))
  const items = (): string[] => view.result.current.items.map((i) => `${i.id} ${String(i.doc.body)}`)
  await waitFor(() => expect(LiveSocket.made).toHaveLength(1))
  open()
  act(() => LiveSocket.made[0].refuse())
  // So much was missed that the newest page doesn't reach back to it.
  server.rows = []
  for (const n of [50, 51]) write(n)
  server.more = true
  await later(6000)
  await waitFor(() => expect(LiveSocket.made).toHaveLength(2))
  let go: () => void = () => {}
  server.gate = new Promise((r) => { go = r })
  open()
  say(52)
  say(51, 'changed')
  await act(async () => { server.gate = null; go() })
  await waitFor(() => expect(items()).toEqual(['m50 m50', 'm51 changed', 'm52 m52']))
})

it('a live one that comes before the read is no sign that nothing is missing before it', async () => {
  const view = renderHook(() => useOverlayChatter({ scope: far, addr: 'a', conversationId: 'c1', enabled: true }))
  await waitFor(() => expect(LiveSocket.made).toHaveLength(1))
  let go: () => void = () => {}
  server.gate = new Promise((r) => { go = r })
  server.rows = []
  for (const n of [8, 9]) write(n)
  server.more = true
  open()
  say(9)
  await act(async () => { server.gate = null; go() })
  await waitFor(() => expect(view.result.current.items.map((i) => i.id)).toEqual(['m8', 'm9']))
  expect(view.result.current.hasMore).toBe(true)
})

it('the first start fails: it says why, and tries on by itself until it is there', async () => {
  server.out = true
  const view = renderHook(() => useOverlayChatter({ scope: far, addr: 'a', conversationId: 'c1', enabled: true }))
  await waitFor(() => expect(view.result.current.error).toBe('no line'))
  await later(5000)
  server.out = false
  await later(10_000)
  await waitFor(() => expect(view.result.current.items.map((i) => i.id)).toEqual(['m1']))
  expect([view.result.current.error, view.result.current.loading]).toEqual([null, false])
})

it('the read as the line opens fails: it is made up for, and no error covers what is there', async () => {
  const view = renderHook(() => useOverlayChatter({ scope: far, addr: 'a', conversationId: 'c1', enabled: true }))
  await waitFor(() => expect(LiveSocket.made).toHaveLength(1))
  write(2)
  server.out = true
  open()
  await later(0)
  expect([view.result.current.error, view.result.current.items.length]).toEqual([null, 1])
  server.out = false
  await later(5000)
  await waitFor(() => expect(view.result.current.items.map((i) => i.id)).toEqual(['m1', 'm2']))
})

it('the computer wakes: a lost line is made again at once, with what was missed; an open one stays', async () => {
  const view = renderHook(() => useOverlayChatter({ scope: far, addr: 'a', conversationId: 'c1', enabled: true }))
  await waitFor(() => expect(LiveSocket.made).toHaveLength(1))
  open()
  await later(0)
  act(() => backOnline())
  await later(100)
  expect(LiveSocket.made.map((l) => l.readyState)).toEqual([1])
  act(() => LiveSocket.made[0].refuse())
  write(2)
  act(() => backOnline())
  await later(50)
  await waitFor(() => expect(LiveSocket.made).toHaveLength(2))
  await waitFor(() => expect(view.result.current.items.map((i) => i.id)).toEqual(['m1', 'm2']))
})

it('after a real sleep an open line to a server elsewhere is made anew, with what was missed; this computer’s own stays', async () => {
  for (const remote of [true, false]) {
    LiveSocket.made = []
    server.rows = []
    write(1)
    const at = Object.create(primaryScope(), { isRemote: { value: remote }, hostKey: { value: `h-${remote}` } }) as ServerScope
    const view = renderHook(() => useOverlayChatter({ scope: at, addr: 'a', conversationId: 'c1', enabled: true }))
    await waitFor(() => expect(LiveSocket.made).toHaveLength(1))
    open()
    await later(0)
    // It died over there, and nothing here says so.
    write(2)
    act(() => backOnline(true))
    await later(50)
    expect(LiveSocket.made.map((l) => Math.min(l.readyState, 2))).toEqual(remote ? [2, 0] : [1])
    if (remote) open()
    if (remote) await waitFor(() => expect(view.result.current.items.map((i) => i.id)).toEqual(['m1', 'm2']))
    view.unmount()
  }
})

it('online again while a try hangs, after many that failed: the next one is now, not after the long pause', async () => {
  renderHook(() => useOverlayChatter({ scope: far, addr: 'a', conversationId: 'c1', enabled: true }))
  await waitFor(() => expect(LiveSocket.made).toHaveLength(1))
  /** Until one is being made. */
  const trying = async (): Promise<void> => { for (let i = 0; i < 200 && LiveSocket.made.at(-1)!.readyState !== 0; i++) await later(500) }
  for (let i = 0; i < 6; i++) {
    await trying()
    act(() => LiveSocket.made.at(-1)!.refuse())
  }
  await trying()
  expect(LiveSocket.made).toHaveLength(7)
  const had = LiveSocket.made.length
  act(() => backOnline())
  await later(100)
  expect([LiveSocket.made.length, LiveSocket.made.at(-1)!.readyState]).toEqual([had + 1, 0])
})

it('closed and opened again: it loads, and says when there is more or why not, as the first time', async () => {
  server.more = true
  const view = renderHook(({ enabled }) => useOverlayChatter({ scope: far, addr: 'a', conversationId: 'c1', enabled }), { initialProps: { enabled: true } })
  await waitFor(() => expect(view.result.current.hasMore).toBe(true))
  view.rerender({ enabled: false })
  expect([view.result.current.items.length, view.result.current.hasMore]).toEqual([0, false])
  view.rerender({ enabled: true })
  expect(view.result.current.loading).toBe(true)
  await waitFor(() => expect([view.result.current.items.length, view.result.current.hasMore]).toEqual([1, true]))
  view.rerender({ enabled: false })
  server.out = true
  view.rerender({ enabled: true })
  await waitFor(() => expect(view.result.current.error).toBe('no line'))
})

it('a line that says both `error` and `close` is lost once: the pause doubles, it isn’t four times as long', async () => {
  vi.spyOn(Math, 'random').mockReturnValue(0.5)
  renderHook(() => useOverlayChatter({ scope: far, addr: 'a', conversationId: 'c1', enabled: true }))
  await waitFor(() => expect(LiveSocket.made).toHaveLength(1))
  act(() => LiveSocket.made[0].refuse())
  await later(1_500)
  expect(LiveSocket.made).toHaveLength(2)
  act(() => LiveSocket.made[1].refuse())
  await later(2_000)
  expect(LiveSocket.made).toHaveLength(3)
  vi.restoreAllMocks()
})

it('the chat moves while a pause is waited out: it follows at once', async () => {
  renderHook(() => useOverlayChatter({ scope: far, addr: 'a', conversationId: 'c1', enabled: true }))
  await waitFor(() => expect(LiveSocket.made).toHaveLength(1))
  // The read as the line opens fails: the line is there, and a pause runs.
  server.out = true
  open()
  await later(0)
  server.out = false
  act(() => (LiveSocket.made[0] as unknown as { onmessage: (e: { data: string }) => void }).onmessage({ data: JSON.stringify({ collection: 'moved', from: 'c1', to: 'c2', conversation_id: 'c2' }) }))
  await later(50)
  expect(LiveSocket.made).toHaveLength(2)
})
