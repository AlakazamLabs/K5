// @vitest-environment jsdom
// Whoever asked for a socket takes it back as they go, so that the chat on screen never waits behind, or pays for, one
// nobody wants any more. And what comes back on screen moves to the front, wherever it was.
import { act, cleanup, render, renderHook, waitFor } from '@testing-library/react'
import { useState } from 'react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { PageLiveContext, TabVisibilityContext, useOnScreenRef } from '@/contexts/TabVisibilityContext'
import { LiveSocket } from '@/test-utils/live-socket'
import type { ServerScope } from '@/kessel/server-scope'

vi.mock('@/kessel/daemon-ws', async (real) => ({
  ...(await real<typeof import('@/kessel/daemon-ws')>()),
  getDaemonWs: async () => ({ host: 'far', port: 1, token: 't', secure: true }),
  daemonWsBase: () => 'wss://far',
}))
vi.mock('@/lib/daemon-cli', async (real) => ({
  ...(await real<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: async (_: unknown, path: string) => (path === 'thread' || path === 'chatter' ? { conversation_id: 'c1', items: [], has_more: false } : {}),
  daemonCliPost: async () => ({}),
}))

import { primaryScope } from '@/kessel/server-scope'
import { gridDialBackoffRemainingMs, gridDialInflightForTests, openQueuedWebSocket, resetGridDialQueueForTests } from '@/lib/grid-dial-queue'
import { subscribeToActiveState, subscribeToWorkspaceSessionEvents, subscribeToWorkspaceTabEvents } from '@/stores/session-events'
import { useOverlayChatter } from '@/components/SessionView/useOverlayChatter'
import { useOverlayThread } from '@/components/SessionView/useOverlayThread'

const far = Object.create(primaryScope(), { isRemote: { value: true }, hostKey: { value: 'far' } }) as ServerScope
const real = globalThis.WebSocket
const wait = (ms = 0): Promise<void> => act(async () => { await new Promise((r) => setTimeout(r, ms)) })
beforeEach(() => {
  resetGridDialQueueForTests()
  LiveSocket.made = []
  globalThis.WebSocket = LiveSocket as unknown as typeof WebSocket
})
afterEach(() => {
  cleanup()
  globalThis.WebSocket = real
})

const owners: [string, () => () => void][] = [
  ['the Thread', () => renderHook(() => useOverlayThread({ scope: far, addr: 'a', conversationId: 'c1', enabled: true })).unmount],
  ['Chatter', () => renderHook(() => useOverlayChatter({ scope: far, addr: 'a', conversationId: 'c1', enabled: true })).unmount],
  ['a workspace’s session events', () => subscribeToWorkspaceSessionEvents(far, '/w', {})],
  ['a workspace’s tab events', () => subscribeToWorkspaceTabEvents(far, '/w', {} as never)],
  ['the Active list', () => subscribeToActiveState(far)],
]

it.each(owners)('%s goes while its socket connects: the place is free at once, and the server is not blamed', async (_name, start) => {
  for (let i = 0; i < 4; i++) {
    const stop = start()
    await waitFor(() => expect(LiveSocket.made).toHaveLength(i + 1))
    stop()
    await wait()
    expect(LiveSocket.made[i].readyState).toBe(3)
    expect(gridDialInflightForTests(far)).toBe(0)
  }
  expect(gridDialBackoffRemainingMs(far)).toBe(0)
})

it.each(owners)('%s goes while it waits its turn: it never dials', async (_name, start) => {
  const kept = { signal: new AbortController().signal }
  void openQueuedWebSocket(far, 'one', kept)
  void openQueuedWebSocket(far, 'two', kept)
  await wait()
  const stop = start()
  await wait(30)
  stop()
  LiveSocket.made[0].open()
  LiveSocket.made[1].open()
  await wait(30)
  expect(LiveSocket.made.map((s) => s.url)).toEqual(['one', 'two'])
})

it('back from Home, Projects or Settings, or from another tab: its socket moves to the front', async () => {
  const kept = { signal: new AbortController().signal }
  let show: (v: { page: boolean; tab: boolean }) => void = () => {}
  function Chat(): null {
    const onScreen = useOnScreenRef()
    useState(() => { void openQueuedWebSocket(far, 'the chat', { ...kept, background: () => !onScreen.current }) })
    return null
  }
  function App(): React.JSX.Element {
    const [at, set] = useState({ page: false, tab: true })
    show = set
    return <PageLiveContext.Provider value={at.page}><TabVisibilityContext.Provider value={at.tab}><Chat /></TabVisibilityContext.Provider></PageLiveContext.Provider>
  }
  for (const from of [{ page: false, tab: true }, { page: true, tab: false }]) {
    resetGridDialQueueForTests()
    LiveSocket.made = []
    void openQueuedWebSocket(far, 'kept', { ...kept, background: () => true })
    await wait()
    const view = render(<App />)
    act(() => show(from))
    await wait()
    expect(LiveSocket.made.map((s) => s.url)).toEqual(['kept'])
    act(() => show({ page: true, tab: true }))
    await wait()
    expect(LiveSocket.made.map((s) => s.url)).toEqual(['kept', 'the chat'])
    view.unmount()
  }
})

it('Chatter, which has no way back from a closed line of its own yet, is not closed for a slow answer', async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true })
  try {
    renderHook(() => useOverlayChatter({ scope: far, addr: 'a', conversationId: 'c1', enabled: true }))
    await waitFor(() => expect(LiveSocket.made).toHaveLength(1))
    await act(async () => { await vi.advanceTimersByTimeAsync(120_000) })
    expect(LiveSocket.made[0].readyState).toBe(0)
  } finally {
    vi.useRealTimers()
  }
})
