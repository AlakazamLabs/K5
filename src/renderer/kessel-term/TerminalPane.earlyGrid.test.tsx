// @vitest-environment jsdom
// A chat that opens on a server elsewhere dials the session it last said it
// runs beside the spawn (earlyGrid.ts). Until the spawn has named that session
// the socket is nobody's: nothing of it is shown, no key goes to it, and no
// way out leaves it open. The real TerminalPane under jsdom, as in
// TerminalPane.spawnOnce.test.tsx.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { setFlagsFromString } from 'node:v8'
import { runInNewContext } from 'node:vm'
import { act, cleanup, waitFor } from '@testing-library/react'
import { PageLiveContext, TabVisibilityContext } from '@/contexts/TabVisibilityContext'

const h = vi.hoisted(() => ({
  sockets: [] as Array<{ url: string; readyState: number; sent: string[]; onmessage: ((e: { data: string }) => void) | null; onclose: ((e: object) => void) | null }>,
}))

vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({
  readText: vi.fn(async () => ''),
  writeText: vi.fn(async () => undefined),
}))
vi.mock('@/lib/grid-dial-queue', () => ({
  gridDialBackoffRemainingMs: () => 0,
  openQueuedGridWebSocket: vi.fn(async (_scope: unknown, url: string) => {
    const socket = {
      url,
      readyState: 1,
      binaryType: 'blob',
      sent: [] as string[],
      onmessage: null as ((e: { data: string }) => void) | null,
      onopen: null,
      onerror: null,
      onclose: null as ((e: object) => void) | null,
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
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => undefined),
  daemonCliPost: vi.fn(async () => undefined),
}))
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
import { signedInScope } from '@/test-utils/fake-scope'
import { fixedStore, renderInRoom, testRoom } from '@/test-utils/room'
import { useTabsStore } from '@/stores/tabs'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'

const far = Object.create(primaryScope(), { isRemote: { value: true }, connectHost: { value: signedInScope('far').connectHost } }) as ServerScope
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
class StubWebSocket {
  static CONNECTING = 0
  static OPEN = 1
  static CLOSING = 2
  static CLOSED = 3
  readyState = 0
  send(): void {}
  close(): void {
    this.readyState = 3
  }
}

beforeEach(() => {
  vi.stubGlobal('ResizeObserver', StubResizeObserver)
  vi.stubGlobal('WebSocket', StubWebSocket)
  h.sockets = []
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  vi.clearAllMocks()
})

const LIVE = '00000000-0000-4000-8000-0000000000aa'
const OTHER = '00000000-0000-4000-8000-0000000000bb'

/** A spawn that answers when the test says. */
function spawnAnswers(): { posts: () => number; answer: (sessionId: string) => Promise<void>; refuse: (status: number, body: string) => Promise<void> } {
  let give: (r: object) => void = () => { throw new Error('no spawn was sent') }
  const fetchMock = vi.fn((_url: string) => new Promise((ok) => { give = ok }))
  globalThis.fetch = fetchMock as unknown as typeof fetch
  const tell = async (r: object): Promise<void> => { await act(async () => { give(r); await new Promise((f) => setTimeout(f, 0)) }); await settle() }
  return {
    posts: () => fetchMock.mock.calls.filter((c) => String(c[0]).includes('/cli/sessions/v2/spawn')).length,
    answer: (sessionId) => tell({ ok: true, status: 200, json: async () => ({ sessionId, agentName: 'p1', cols: 80, rows: 24, reused: true }), text: async () => '' }),
    refuse: (status, body) => tell({ ok: false, status, json: async () => JSON.parse(body), text: async () => body }),
  }
}
const sessionOf = (i: number): string | null => new URL(h.sockets[i].url).searchParams.get('session')
const settle = (): Promise<void> => act(async () => { await new Promise((r) => setTimeout(r, 40)) })
const run = (text: string) => ({ text, fg: null, bg: null, bold: false, italic: false, underline: false, inverse: false, dim: false, strikeout: false })
const snapshot = (line: string) => ({ event: 'snapshot', payload: { paneId: 'p', cols: 80, rows: 24, grid: Array.from({ length: 24 }, (_, i) => [run(i ? '' : line)]), scrollback: [], cursor: { row: 0, col: 0, visible: true }, version: 1, displayOffset: 0, mouseReport: false, sgrMouse: false, altScreen: false } })
/** The server says `frame` on socket `i`; to nobody, if nobody listens. */
const say = async (i: number, frame: object): Promise<void> => { act(() => { h.sockets[i].onmessage?.({ data: JSON.stringify(frame) }) }); await settle() }
const shown = (): string => document.body.textContent ?? ''
const type = (key: string): void => { act(() => { document.querySelector('[data-k2-shadow-input]')!.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true })) }) }
const keysSent = (i: number): string => h.sockets[i].sent.map((m) => JSON.parse(m) as { action: string; text?: string }).filter((m) => m.action === 'input').map((m) => m.text).join('')
const onExit = vi.fn()

function pane(props: { holdSpawn?: boolean; liveSession?: string }): React.JSX.Element {
  return (
    <TabVisibilityContext.Provider value={true}>
      <TerminalPane terminalId="agent-chat:p1:a" cwd="/tmp/ws" attachAgentName="p1" retainWhileHidden onChildExit={onExit} {...props} />
    </TabVisibilityContext.Provider>
  )
}

describe('a server elsewhere: the socket is dialed beside the spawn', () => {
  it('at once, held spawn or not; the spawn names the same session: no second one, and what came meanwhile is on screen', async () => {
    const spawn = spawnAnswers()
    const view = renderInRoom(room, pane({ holdSpawn: true, liveSession: LIVE }))
    await settle()
    expect([spawn.posts(), h.sockets.length, sessionOf(0)]).toEqual([0, 1, LIVE])
    await say(0, snapshot('hello from before'))
    view.rerender(pane({ liveSession: LIVE }))
    await settle()
    // Nobody has said yet that this is the agent's.
    expect(shown()).not.toContain('hello from before')
    await spawn.answer(LIVE)
    expect(shown()).toContain('hello from before')
    expect(h.sockets).toHaveLength(1)
    type('k')
    expect(keysSent(0)).toBe('k')
  })

  it('no key goes to it before the spawn has answered', async () => {
    const spawn = spawnAnswers()
    renderInRoom(room, pane({ liveSession: LIVE }))
    await settle()
    await say(0, snapshot('old'))
    if (document.querySelector('[data-k2-shadow-input]')) type('x')
    act(() => { document.querySelector('[data-terminal-container]')?.dispatchEvent(new CustomEvent('k2:terminal-write', { detail: { data: 'y' } })) })
    await settle()
    expect(keysSent(0)).toBe('')
    await spawn.answer(OTHER)
    expect(h.sockets.map((_, i) => keysSent(i)).join('')).toBe('')
  })

  it('the spawn names another session: the early one is closed at once, and nothing it still says is heard', async () => {
    const spawn = spawnAnswers()
    renderInRoom(room, pane({ liveSession: LIVE }))
    await settle()
    const early = h.sockets[0]
    const heard = early.onmessage
    await spawn.answer(OTHER)
    expect(early.readyState).toBe(3)
    expect(h.sockets.map((_, i) => sessionOf(i))).toEqual([LIVE, OTHER])
    act(() => { heard?.({ data: JSON.stringify(snapshot('dying words')) }); heard?.({ data: JSON.stringify({ event: 'child_exit', payload: { exitCode: 1 } }) }) })
    await say(1, snapshot('the real one'))
    expect(shown()).toContain('the real one')
    expect(shown()).not.toContain('dying words')
    expect(onExit).not.toHaveBeenCalled()
    type('k')
    expect([keysSent(0), keysSent(1)]).toEqual(['', 'k'])
  })

  it.each([
    ['a held folder', 403, '{"error":{"code":"folder_not_trusted","hint":"This folder is held."}}'],
    ['a bad request', 400, '{"error":"no"}'],
    ['a pane owned elsewhere', 409, '{"error":"session_owned_elsewhere"}'],
  ])('the spawn is refused (%s): the socket is closed, and nothing it says covers the answer', async (_name, status, body) => {
    const spawn = spawnAnswers()
    renderInRoom(room, pane({ liveSession: LIVE }))
    await settle()
    const heard = h.sockets[0].onmessage
    await spawn.refuse(status, body)
    expect(h.sockets[0].readyState).toBe(3)
    const said = shown()
    act(() => { heard?.({ data: JSON.stringify(snapshot('covers it')) }) })
    await settle()
    expect(shown()).toBe(said)
    expect(h.sockets).toHaveLength(1)
  })

  it.each(['error', 'child_exit'])('its session has ended (%s) before the spawn answers: not a word, and the pane goes its usual way', async (event) => {
    const spawn = spawnAnswers()
    renderInRoom(room, pane({ liveSession: LIVE }))
    await settle()
    await say(0, { event, payload: { message: 'session not found', exitCode: 0 } })
    expect(document.querySelector('[data-testid="terminal-pane-error"]')).toBeNull()
    expect(onExit).not.toHaveBeenCalled()
    expect(h.sockets[0].readyState).toBe(3)
    await spawn.answer(OTHER)
    await say(1, snapshot('the new one'))
    expect(h.sockets.map((_, i) => sessionOf(i))).toEqual([LIVE, OTHER])
    expect(shown()).toContain('the new one')
  })

  it('parked while the spawn is out (Home, Projects): the socket goes too; only hidden behind another agent, it stays', async () => {
    spawnAnswers()
    const at = (tab: boolean, page: boolean): React.JSX.Element => (
      <PageLiveContext.Provider value={page}>
        <TabVisibilityContext.Provider value={tab}>
          <TerminalPane terminalId="agent-chat:p1:a" cwd="/tmp/ws" attachAgentName="p1" retainWhileHidden liveSession={LIVE} />
        </TabVisibilityContext.Provider>
      </PageLiveContext.Provider>
    )
    const view = renderInRoom(room, at(true, true))
    await settle()
    view.rerender(at(false, true))
    await settle()
    expect(h.sockets.map((s) => s.readyState)).toEqual([1])
    view.rerender(at(true, false))
    await settle()
    expect(h.sockets.map((s) => s.readyState)).toEqual([3])
  })

  it('the pane goes away while the spawn is out: the socket goes too', async () => {
    spawnAnswers()
    const view = renderInRoom(room, pane({ liveSession: LIVE }))
    await settle()
    view.unmount()
    await settle()
    expect(h.sockets[0].readyState).toBe(3)
  })

  it('without one, and on this computer, nothing is dialed before the spawn has answered', async () => {
    for (const [r, props] of [[room, {}], [testRoom({ tabs: useTabsStore, activity: { setViewing: vi.fn() }, presence: fixedStore({ roster: [], supported: true }) }), { liveSession: LIVE }]] as const) {
      h.sockets = []
      const spawn = spawnAnswers()
      const view = renderInRoom(r, pane(props))
      await settle()
      expect(h.sockets).toHaveLength(0)
      await spawn.answer(LIVE)
      expect(h.sockets).toHaveLength(1)
      view.unmount()
    }
  })

  it('mounted out of sight and not kept: no socket at all', async () => {
    spawnAnswers()
    renderInRoom(room, (
      <TabVisibilityContext.Provider value={false}>
        <TerminalPane terminalId="agent-chat:p1:a" cwd="/tmp/ws" attachAgentName="p1" liveSession={LIVE} />
      </TabVisibilityContext.Provider>
    ))
    await settle()
    expect(h.sockets).toHaveLength(0)
  })

  it.each(['taken', 'another session', 'its session ended'])('ten kept chats hold nothing of what came early (%s)', async (how) => {
    const spawns: ((r: object) => void)[] = []
    globalThis.fetch = vi.fn(() => new Promise((ok) => { spawns.push(ok as never) })) as unknown as typeof fetch
    renderInRoom(room, (
      <TabVisibilityContext.Provider value={true}>
        {Array.from({ length: 10 }, (_, i) => <TerminalPane key={i} terminalId={`agent-chat:p${i}:a`} cwd="/tmp/ws" attachAgentName={`p${i}`} retainWhileHidden liveSession={LIVE} />)}
      </TabVisibilityContext.Provider>
    ))
    await settle()
    expect([h.sockets.length, spawns.length]).toEqual([10, 10])
    // In a function of its own, so that this one holds none of them.
    const came = ((): WeakRef<object>[] => h.sockets.flatMap((s) => Array.from({ length: 3 }, (_, n) => {
      const frame = { data: JSON.stringify(snapshot(`line ${n}`)) }
      s.onmessage!(frame)
      return new WeakRef(frame)
    })))()
    if (how === 'its session ended') for (const s of h.sockets.slice(0, 10)) s.onmessage!({ data: '{"event":"child_exit","payload":{}}' })
    if (how !== 'its session ended') await act(async () => { for (const give of spawns) give({ ok: true, status: 200, json: async () => ({ sessionId: how === 'taken' ? LIVE : OTHER, agentName: 'p', cols: 80, rows: 24, reused: true }), text: async () => '' }) })
    await settle()
    if (how === 'taken') expect(h.sockets).toHaveLength(10)
    setFlagsFromString('--expose-gc')
    const gc = runInNewContext('gc') as () => void
    const held = (): number => { gc(); return came.filter((f) => f.deref()).length }
    await waitFor(() => expect(held()).toBe(0))
  })
})
