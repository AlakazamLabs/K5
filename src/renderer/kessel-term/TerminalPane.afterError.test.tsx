// @vitest-environment jsdom
// The error page stands in place of the terminal. After it the terminal's elements are new, and all that was bound to
// the ones before is bound to these: the painter, the wheel, a selection, the cursor, a drop. The real TerminalPane
// under jsdom; only its I/O boundaries are mocked.

import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react'
import { TabVisibilityContext } from '@/contexts/TabVisibilityContext'

interface Frame {
  snapshot: { grid: Array<Array<{ text: string }>> }
  selection: unknown
}
const h = vi.hoisted(() => ({
  painter: 'webgl',
  sockets: [] as Array<{
    sent: string[]
    readyState: number
    onmessage: ((e: { data: string }) => void) | null
    onerror: (() => void) | null
    onclose: ((e: { code: number; wasClean: boolean; reason: string }) => void) | null
  }>,
  /** A start is refused. */
  refuse: false,
  /** While set, the server's answer to a start waits for it. */
  answer: null as Promise<void> | null,
  /** Where the painter draws, and what it drew there. */
  host: null as HTMLElement | null,
  frames: [] as unknown[],
}))

vi.mock('@/lib/begun-by', async (importOriginal) => {
  const real = await importOriginal<typeof import('@/lib/begun-by')>()
  return {
    ...real,
    begunBy: (scope: unknown) => ({
      run: async (work: (own: unknown) => Promise<unknown>) => {
        if (h.refuse) throw new real.LoginChangedError({ why: 'nobody', maybeDone: false })
        return work(scope)
      },
      other: () => h.refuse,
      now: () => null,
    }),
  }
})
// Real cell metrics (jsdom measures text as 0×0): without them nothing is painted.
vi.mock('./measurePaneFit', async (importOriginal) => ({
  ...(await importOriginal<typeof import('./measurePaneFit')>()),
  probeCellMetrics: () => ({ width: 8, height: 16 }),
}))
vi.mock('@/lib/grid-dial-queue', () => ({
  gridDialBackoffRemainingMs: () => 0,
  openQueuedGridWebSocket: vi.fn(async (_scope: unknown, _url: string, opts?: { beforeDial?: () => void }) => {
    opts?.beforeDial?.()
    const socket = {
      readyState: 1,
      binaryType: 'blob',
      sent: [] as string[],
      onmessage: null,
      onopen: null,
      onerror: null,
      onclose: null,
      send(data: string) {
        this.sent.push(data)
      },
      close() {
        this.readyState = 3
      },
    }
    h.sockets.push(socket)
    return socket
  }),
}))

vi.mock('./webgl/webglPainter', () => ({
  createWebglPainter: () => ({
    mount: (host: HTMLElement) => {
      h.host = host
      h.frames = []
    },
    setMetrics: () => {},
    render: (frame: unknown) => void h.frames.push(frame),
    onFatal: () => {},
    dispose: () => {
      h.host = null
    },
  }),
}))

vi.mock('@/components/SessionView/ThreadOverlayColumn', async () => {
  const React = await import('react')
  return {
    ThreadOverlayColumn: () => {
      return React.createElement('textarea', { 'data-testid': 'stub-thread-box' })
    },
  }
})

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async () => null),
}))
// Dynamically imported by the drag-drop effect — must be inert or the
// real module's transformCallback rejects outside any test body.
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => undefined),
  daemonCliPost: vi.fn(async () => undefined),
}))
// Same module TerminalPane imports as '../kessel/daemon-ws' — this test
// file lives in the same directory, so the specifier resolves identically.
vi.mock('../kessel/daemon-ws', () => ({
  getDaemonWs: vi.fn(async () => ({ port: 9, token: 'tok', host: '127.0.0.1' })),
  invalidateDaemonWs: vi.fn(),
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
vi.mock('@/lib/handle-remote-drop', () => ({
  executeRemoteDrop: vi.fn(async () => undefined),
}))
vi.mock('@/components/Terminal/TerminalComposeBar', () => ({
  TerminalComposeBar: () => null,
}))

// Stores — selector-hook and/or getState() shapes, matching how
// TerminalPane consumes each one.
vi.mock('@/stores/terminal-settings', () => {
  const state = {
    fontSize: 13,
    linkClickMode: 'click',
    get painter() { return h.painter },
    openLinksInSplitPane: false,
  }
  return {
    useTerminalSettingsStore: Object.assign(
      (sel: (s: typeof state) => unknown) => sel(state),
      { getState: () => state },
    ),
  }
})
const tabsApi = vi.hoisted(() => ({
  releasePaneOwnedElsewhere: vi.fn(),
}))
vi.mock('@/stores/tabs', () => ({
  useTabsStore: {
    getState: () => ({
      setTerminalSandboxBackend: vi.fn(),
      setTerminalConversationId: vi.fn(),
      setTabTitle: vi.fn(),
      tabs: [],
      extraGroups: [],
      releasePaneOwnedElsewhere: tabsApi.releasePaneOwnedElsewhere,
    }),
  },
}))
vi.mock('@/stores/window-focus', () => ({
  useWindowFocusStore: {
    getState: () => ({ isFocused: true }),
    subscribe: () => () => undefined,
  },
}))
vi.mock('@/stores/session-labels', () => ({
  useSessionLabelsStore: {
    getState: () => ({ setSessionLabel: vi.fn() }),
  },
}))
vi.mock('@/stores/active-agents', () => ({
  useActiveAgentsStore: {
    getState: () => ({
      agents: new Map(),
    }),
  },
}))
vi.mock('@/stores/connect-host', () => ({
  useConnectHostStore: {
    getState: () => ({ activeHost: 'local' }),
  },
  // S5 — the window-mode store (imported via TerminalPane) registers a
  // host-switch listener at module scope.
  onActiveHostChange: () => () => {},
}))



import { TerminalPane } from './TerminalPane'
import { renderInRoom, fixedStore, testRoom } from '@/test-utils/room'
import { useTabsStore } from '@/stores/tabs'
import { useSettingsStore } from '@/stores/settings'

const room = testRoom({
  tabs: useTabsStore,
  activity: { setViewing: vi.fn() },
  presence: fixedStore({ roster: [], supported: true }),
})

class StubResizeObserver {
  constructor(public cb: ResizeObserverCallback) {}
  observe(): void {}
  unobserve(): void {}
  disconnect(): void {}
}
class StubWebSocket {
  static CONNECTING = 0
  static OPEN = 1
  static CLOSING = 2
  static CLOSED = 3
  readyState = 0
  send(): void {}
  close(): void {}
}

beforeEach(() => {
  vi.stubGlobal('ResizeObserver', StubResizeObserver)
  vi.stubGlobal('WebSocket', StubWebSocket)
  globalThis.fetch = vi.fn(async () => {
    if (h.answer) await h.answer
    return {
      ok: true,
      status: 200,
      json: async () => ({ sessionId: 's1', agentName: 'tab-test', cols: 0, rows: 0, reused: true }),
      text: async () => '',
    }
  }) as unknown as typeof fetch
  Object.assign(h, { painter: 'webgl', sockets: [], refuse: false, answer: null, host: null, frames: [] })
  useSettingsStore.setState({ settingsOpen: false })
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  vi.clearAllMocks()
})

const pane = (): React.JSX.Element => (
  <TabVisibilityContext.Provider value={true}>
    <TerminalPane terminalId="after-error" cwd="/tmp/ws" />
  </TabVisibilityContext.Provider>
)

const run = (text: string) => ({ text, fg: null, bg: null, bold: false, italic: false, underline: false, inverse: false, dim: false, strikeout: false })
let version = 1
const picture = (text: string): string => {
  version += 1
  return JSON.stringify({
    event: 'snapshot',
    payload: {
      paneId: 'p', cols: 80, rows: 24,
      grid: Array.from({ length: 24 }, (_, i) => [run(i === 0 ? text : '')]),
      scrollback: Array.from({ length: 40 }, (_, i) => [run(`earlier ${i}`)]),
      cursor: { row: 0, col: 0, visible: true }, version, displayOffset: 0,
      mouseReport: false, sgrMouse: false, altScreen: false,
    },
  })
}
const wait = (ms: number): Promise<void> => act(async () => { await new Promise((r) => setTimeout(r, ms)) })
/** The server's picture on the newest line. */
async function comes(n: number, text: string): Promise<void> {
  await waitFor(() => expect(h.sockets).toHaveLength(n), { timeout: 5_000 })
  await waitFor(() => expect(h.sockets[n - 1].onmessage).toBeTruthy())
  act(() => h.sockets[n - 1].onmessage?.({ data: picture(text) }))
  await wait(40)
}
const container = (): HTMLElement => document.querySelector<HTMLElement>('[data-terminal-container]')!
const lastFrame = (): Frame => h.frames.at(-1) as Frame
/** What is drawn in the terminal on screen now. */
const drawn = (): string => {
  if (h.painter === 'dom') return container()?.textContent ?? ''
  if (!h.host?.isConnected || !container()?.contains(h.host) || h.frames.length === 0) return ''
  return lastFrame().snapshot.grid.flat().map((c) => c.text).join('')
}
/** The line ends and a start is refused: the page is there. */
async function pageComes(): Promise<void> {
  h.refuse = true
  act(() => {
    const line = h.sockets.at(-1)!
    line.readyState = 3
    line.onclose?.({ code: 1006, wasClean: false, reason: '' })
  })
  await screen.findByTestId('terminal-pane-error', {}, { timeout: 5_000 })
  expect(container()).toBeNull()
  h.refuse = false
}
const startAgain = (): void => void fireEvent.click(screen.getByRole('button', { name: 'Start it again' }))
const typed = (n: number): string[] =>
  h.sockets[n - 1].sent.map((m) => JSON.parse(m) as { action?: string; text?: string }).filter((m) => m.action === 'input').map((m) => m.text ?? '')

/** All that a person does with a terminal, on the elements that are there now. */
async function works(n: number): Promise<void> {
  await waitFor(() => expect(document.activeElement).toBe(container().querySelector('textarea')))
  // The wheel is the terminal's own, not the page's.
  expect(fireEvent.wheel(container(), { deltaY: -40 })).toBe(false)
  act(() => void container().dispatchEvent(new CustomEvent('k2:terminal-write', { detail: { data: 'dropped' } })))
  expect(typed(n)).toEqual(['dropped'])
  fireEvent.keyDown(document.activeElement!, { key: 'ArrowLeft', code: 'ArrowLeft' })
  expect(typed(n)).toHaveLength(2)
  if (h.painter === 'dom') return
  fireEvent.mouseDown(container(), { button: 0, clientX: 4, clientY: 4 })
  fireEvent.mouseMove(window, { clientX: 60, clientY: 4 })
  fireEvent.mouseUp(window, { clientX: 60, clientY: 4 })
  await wait(40)
  expect(lastFrame().selection).not.toBeNull()
}

it.each(['webgl', 'dom'])('a start is refused, and is made again from the page (%s): the terminal is drawn and works', async (painter) => {
  h.painter = painter
  renderInRoom(room, pane())
  await comes(1, 'first')
  expect(drawn()).toContain('first')
  await pageComes()
  startAgain()
  await comes(2, 'second')
  expect(drawn()).toContain('second')
  await works(2)
}, 20_000)

it.each(['webgl', 'dom'])('the line fails, and the terminal comes back by itself (%s): it is drawn and works', async (painter) => {
  h.painter = painter
  renderInRoom(room, pane())
  await comes(1, 'first')
  act(() => {
    h.sockets[0].readyState = 3
    h.sockets[0].onerror?.()
  })
  await screen.findByTestId('terminal-pane-error')
  await comes(2, 'second')
  expect(drawn()).toContain('second')
  await works(2)
}, 20_000)

it('what was drawn before is there again at once, before the server has answered', async () => {
  renderInRoom(room, pane())
  await comes(1, 'first')
  await pageComes()
  h.answer = new Promise<void>(() => undefined)
  startAgain()
  await wait(40)
  expect(h.sockets).toHaveLength(1)
  expect(drawn()).toContain('first')
}, 20_000)
