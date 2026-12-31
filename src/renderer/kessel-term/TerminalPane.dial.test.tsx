// @vitest-environment jsdom
// The terminal's dial in the real queue (lib/grid-dial-queue.ts): taken back when the pane goes or is parked in the
// middle of it, and not when the same session is only shown or hidden. The real TerminalPane under jsdom, as in
// TerminalPane.spawnOnce.test.tsx.

import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { act, cleanup, waitFor } from '@testing-library/react'
import { PageLiveContext, TabVisibilityContext } from '@/contexts/TabVisibilityContext'

vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({
  readText: vi.fn(async () => ''),
  writeText: vi.fn(async () => undefined),
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => undefined),
  daemonCliPost: vi.fn(async () => undefined),
}))
vi.mock('../kessel/daemon-ws', () => ({
  getDaemonWs: vi.fn(async () => ({ port: 9, token: 'tok', host: '127.0.0.1' })),
  invalidateDaemonWs: vi.fn(),
  markLocalDaemonCredsStale: vi.fn(),
  daemonHttpBase: () => 'http://127.0.0.1:9',
  daemonWsBase: () => 'ws://127.0.0.1:9',
}))
vi.mock('@/lib/remote-session', () => ({
  isPossibleAuthFailure: () => false,
  isPasswordChangeRequired: () => false,
  requirePasswordRotation: vi.fn(),
  reviveRemoteSession: vi.fn(async () => 'still-valid'),
}))
vi.mock('@/lib/file-drag', () => ({
  bracketPaste: (t: string) => t,
  isImagePath: () => false,
  quotePathForImageDrop: (p: string) => p,
}))
vi.mock('@/lib/handle-remote-drop', () => ({ executeRemoteDrop: vi.fn(async () => undefined) }))
vi.mock('@/components/Terminal/TerminalComposeBar', () => ({ TerminalComposeBar: () => null }))
vi.mock('@/stores/terminal-settings', () => {
  const state = { fontSize: 13, linkClickMode: 'click', painter: 'dom', openLinksInSplitPane: false }
  return {
    useTerminalSettingsStore: Object.assign((sel: (s: typeof state) => unknown) => sel(state), { getState: () => state }),
  }
})
vi.mock('@/stores/tabs', () => ({
  useTabsStore: {
    getState: () => ({
      setTerminalSandboxBackend: vi.fn(),
      setTerminalConversationId: vi.fn(),
      setTabTitle: vi.fn(),
      tabs: [],
      extraGroups: [],
      releasePaneOwnedElsewhere: vi.fn(),
    }),
  },
}))
vi.mock('@/stores/window-focus', () => ({
  useWindowFocusStore: { getState: () => ({ isFocused: true }), subscribe: () => () => undefined },
}))
vi.mock('@/stores/session-labels', () => ({
  useSessionLabelsStore: { getState: () => ({ setSessionLabel: vi.fn() }) },
}))
vi.mock('@/stores/active-agents', () => ({
  useActiveAgentsStore: { getState: () => ({ agents: new Map() }) },
}))
vi.mock('@/stores/connect-host', () => ({
  useConnectHostStore: { getState: () => ({ activeHost: 'local' }) },
  activeHostKey: () => 'local',
  onActiveHostChange: () => () => {},
}))

import { TerminalPane } from './TerminalPane'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { gridDialBackoffRemainingMs, gridDialInflightForTests, noteGridDialFailure, openQueuedWebSocket, resetGridDialQueueForTests } from '@/lib/grid-dial-queue'
import { LiveSocket } from '@/test-utils/live-socket'
import { signedInScope } from '@/test-utils/fake-scope'
import { fixedStore, renderInRoom, testRoom } from '@/test-utils/room'
import { useTabsStore } from '@/stores/tabs'
import { getDaemonWs } from '../kessel/daemon-ws'
import { daemonCliGet } from '@/lib/daemon-cli'

const far = Object.create(primaryScope(), { isRemote: { value: true }, hostKey: { value: 'far' }, connectHost: { value: signedInScope('far').connectHost }, creds: { value: async () => ({ port: 9, token: 'ana-1', host: '127.0.0.1' }) } }) as ServerScope
const room = testRoom({
  scope: far,
  tabs: useTabsStore,
  activity: { setViewing: vi.fn() },
  presence: fixedStore({ roster: [], supported: true }),
})

class StubResizeObserver {
  observe(): void {}
  unobserve(): void {}
  disconnect(): void {}
}

beforeEach(() => {
  vi.stubGlobal('ResizeObserver', StubResizeObserver)
  vi.stubGlobal('WebSocket', LiveSocket)
  resetGridDialQueueForTests()
  LiveSocket.made = []
  globalThis.fetch = vi.fn(async () => ({ ok: true, status: 200, json: async () => ({ sessionId: 's1', agentName: 'a', cols: 80, rows: 24, reused: true }), text: async () => '' })) as unknown as typeof fetch
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  vi.clearAllMocks()
})

const wait = (ms = 20): Promise<void> => act(async () => { await new Promise((r) => setTimeout(r, ms)) })
const pane = (at: { tab: boolean; page?: boolean }): React.JSX.Element => (
  <PageLiveContext.Provider value={at.page ?? true}>
    <TabVisibilityContext.Provider value={at.tab}>
      <TerminalPane terminalId="agent-chat:p1:a" cwd="/w" attachAgentName="a" retainWhileHidden />
    </TabVisibilityContext.Provider>
  </PageLiveContext.Provider>
)
const dialing = (n: number): Promise<void> => waitFor(() => expect(LiveSocket.made).toHaveLength(n))
const kept = { signal: new AbortController().signal }

it('evicted while it connects: the place is free at once, and the server is not blamed', async () => {
  for (let i = 1; i <= 4; i++) {
    const view = renderInRoom(room, pane({ tab: true }))
    await dialing(i)
    view.unmount()
    await wait()
    expect(LiveSocket.made[i - 1].readyState).toBe(3)
    expect(gridDialInflightForTests(far)).toBe(0)
  }
  expect(gridDialBackoffRemainingMs(far)).toBe(0)
})

it('parked while it connects (Home, Projects): the same, and it dials again on the way back', async () => {
  const view = renderInRoom(room, pane({ tab: true }))
  await dialing(1)
  view.rerender(pane({ tab: true, page: false }))
  await wait()
  expect([LiveSocket.made[0].readyState, gridDialInflightForTests(far)]).toEqual([3, 0])
  view.rerender(pane({ tab: true, page: true }))
  await dialing(2)
})

it('shown, and hidden, while it connects: the same handshake goes on', async () => {
  const view = renderInRoom(room, pane({ tab: false }))
  await dialing(1)
  view.rerender(pane({ tab: true }))
  await wait()
  view.rerender(pane({ tab: false }))
  await wait()
  view.rerender(pane({ tab: true }))
  await wait()
  expect(LiveSocket.made).toHaveLength(1)
  expect(LiveSocket.made[0].readyState).toBe(0)
  act(() => LiveSocket.made[0].open())
  await wait()
  // The pane has it.
  expect((LiveSocket.made[0] as unknown as WebSocket).onmessage).toBeTruthy()
  expect([LiveSocket.made.length, LiveSocket.made[0].readyState]).toEqual([1, 1])
})

it('shown while it waits behind the kept ones: it goes at once', async () => {
  void openQueuedWebSocket(far, 'kept', { ...kept, background: () => true })
  const view = renderInRoom(room, pane({ tab: false }))
  await wait(40)
  expect(LiveSocket.made).toHaveLength(1)
  for (let i = 0; i < 3; i++) noteGridDialFailure(far, undefined, true)
  view.rerender(pane({ tab: true }))
  await dialing(2)
})

it('shown between two tries: the next one is now, not after the wait', async () => {
  const view = renderInRoom(room, pane({ tab: false }))
  for (let i = 1; i <= 2; i++) {
    await waitFor(() => expect(LiveSocket.made).toHaveLength(i), { timeout: 2000 })
    act(() => LiveSocket.made[i - 1].refuse())
  }
  await wait()
  // Half a second to go.
  view.rerender(pane({ tab: true }))
  await wait(60)
  expect(LiveSocket.made).toHaveLength(3)
})
