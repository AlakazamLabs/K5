// @vitest-environment jsdom
// TerminalPane `takesInput`: the one gate every send of the person's passes.
// Shut, nothing reaches the session (keys, paste, IME, the menu's Paste and
// Clear, drops and k2:terminal-write, mouse and wheel reports), a press is
// not reported (nor its release once the gate opens) and opens no link.
// Open, the pane types as always. A source guard keeps every input frame
// behind the gate. The real TerminalPane under jsdom, I/O mocked as in
// TerminalPane.contextMenu.test.tsx.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, configure, fireEvent, waitFor } from '@testing-library/react'
import { TabVisibilityContext } from '@/contexts/TabVisibilityContext'

// On a busy machine running the whole suite, the async clipboard path can
// take longer than waitFor's 1 s default (one release gate failed on it).
configure({ asyncUtilTimeout: 5_000 })

const h = vi.hoisted(() => ({
  sockets: [] as Array<{ sent: string[]; onmessage: ((e: { data: string }) => void) | null }>,
  /** The app window's focus (alt-tab away and back). */
  focus: { on: true, subs: new Set<(s: { isFocused: boolean }) => void>() },
  /** The message box's way into the terminal (`onInjectInput`), as last drawn. */
  inject: null as ((data: string) => void) | null,
}))

vi.mock('@/lib/grid-dial-queue', () => ({
  gridDialBackoffRemainingMs: () => 0,
  openQueuedGridWebSocket: vi.fn(async () => {
    const socket = {
      readyState: 1,
      binaryType: 'blob',
      sent: [] as string[],
      onmessage: null as ((e: { data: string }) => void) | null,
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
vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({
  readText: vi.fn(async () => 'echo pasted'),
  writeText: vi.fn(async () => undefined),
}))
// Real cell metrics (jsdom measures text as 0×0), so a press over the grid
// maps to a cell and a forwarded one would be encoded and sent.
vi.mock('./measurePaneFit', async (importOriginal) => ({
  ...(await importOriginal<typeof import('./measurePaneFit')>()),
  probeCellMetrics: () => ({ width: 8, height: 16 }),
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
// A marker in place of the message box, so where one is drawn can be seen.
vi.mock('@/components/Terminal/TerminalComposeBar', () => ({
  TerminalComposeBar: (p: { onInjectInput?: (data: string) => void }) => {
    h.inject = p.onInjectInput ?? null
    return <div data-test-compose-bar="" />
  },
}))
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
  useWindowFocusStore: {
    getState: () => ({ isFocused: h.focus.on }),
    subscribe: (fn: (s: { isFocused: boolean }) => void) => {
      h.focus.subs.add(fn)
      return () => void h.focus.subs.delete(fn)
    },
  },
}))
vi.mock('@/stores/session-labels', () => ({
  useSessionLabelsStore: { getState: () => ({ setSessionLabel: vi.fn() }) },
}))
vi.mock('@/stores/active-agents', () => ({
  useActiveAgentsStore: { getState: () => ({ agents: new Map() }) },
}))
vi.mock('@/stores/connect-host', () => ({
  useConnectHostStore: { getState: () => ({ activeHost: 'local' }) },
  onActiveHostChange: () => () => {},
}))

import { TerminalPane } from './TerminalPane'
import { fixedStore, renderInRoom, testRoom } from '@/test-utils/room'
import { useTabsStore } from '@/stores/tabs'
import { useContextMenuStore } from '@/stores/context-menu'
import { useWindowModeStore } from '@/stores/window-mode'
import { useLayoutEffect, useState } from 'react'
import ContextMenu from '@/components/ContextMenu/ContextMenu'
import { readText } from '@tauri-apps/plugin-clipboard-manager'
import { __resetActiveViewerDedupForTests, recordSentActive } from './activeViewer'

const room = testRoom({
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

function run(text: string) {
  return { text, fg: null, bg: null, bold: false, italic: false, underline: false, inverse: false, dim: false, strikeout: false }
}

const rafCallbacks = new Map<number, FrameRequestCallback>()
let nextRafId = 0

/** Drain queued requestAnimationFrame callbacks inside act() so state
 *  updates from the frame coalescer and their passive effects
 *  (snapshotRef, scaleLayoutRef) commit before any test event fires. */
function flushAnimationFrames(): void {
  act(() => {
    while (rafCallbacks.size > 0) {
      const pending = [...rafCallbacks.values()]
      rafCallbacks.clear()
      for (const cb of pending) cb(performance.now())
    }
  })
}

beforeEach(() => {
  rafCallbacks.clear()
  nextRafId = 0
  vi.stubGlobal('ResizeObserver', StubResizeObserver)
  vi.stubGlobal('WebSocket', StubWebSocket)
  vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => {
    const id = ++nextRafId
    rafCallbacks.set(id, cb)
    return id
  })
  vi.stubGlobal('cancelAnimationFrame', (id: number) => {
    rafCallbacks.delete(id)
  })
  globalThis.fetch = vi.fn(async () => ({
    ok: true,
    status: 200,
    json: async () => ({ sessionId: 's1', agentName: 'tab-test', cols: 0, rows: 0, reused: false }),
    text: async () => '',
  })) as unknown as typeof fetch
  h.sockets = []
  useWindowModeStore.setState({ mode: 'claimer', resolved: false })
})

afterEach(() => {
  useContextMenuStore.getState().close()
  window.getSelection()?.removeAllRanges()
  cleanup()
  rafCallbacks.clear()
  vi.unstubAllGlobals()
  vi.clearAllMocks()
  __resetActiveViewerDedupForTests()
  h.focus.on = true
  h.focus.subs.clear()
})

/** Mount a pane (and the app's menu) and feed it a snapshot whose first
 *  rows read `lines`. Returns the pane's grid container. */
let setGate: (open: boolean) => void = () => undefined
let setSized: (sized: boolean) => void = () => undefined
let setClaimOn: (n: number) => void = () => undefined
let setClaimHeld: (b: boolean | undefined) => void = () => undefined
interface PaneOpts {
  mouseReport?: boolean
  open?: boolean
  picture?: boolean
  sized?: boolean
  composeBars?: boolean
  claimOn?: number
  claimHeld?: boolean
}
function Gated({ opts }: { opts: PaneOpts }): React.JSX.Element {
  const [open, set] = useState(opts.open === true)
  const [sized, size] = useState(opts.sized !== false)
  const [claimOn, claim] = useState<number | undefined>(opts.claimOn)
  const [claimHeld, hold] = useState<boolean | undefined>(opts.claimHeld)
  setClaimHeld = hold
  setGate = set
  setSized = size
  setClaimOn = claim
  return (
    <TerminalPane
      terminalId="pg-gate"
      cwd="/tmp/ws"
      takesInput={open}
      pictureWhenShut={opts.picture === true}
      syncSizeOnShow={sized}
      composeBars={opts.composeBars !== false}
      claimOn={claimOn}
      claimHeld={claimHeld}
    />
  )
}

async function readyPane(lines: string[], opts: PaneOpts = {}): Promise<HTMLElement> {
  renderInRoom(
    room,
    <TabVisibilityContext.Provider value={true}>
      <Gated opts={opts} />
      <ContextMenu />
    </TabVisibilityContext.Provider>,
  )
  await waitFor(() => expect(h.sockets.length).toBe(1))
  await waitFor(() => expect(h.sockets[0].onmessage).toBeTruthy())
  act(() => {
    h.sockets[0].onmessage?.({
      data: JSON.stringify({
        event: 'snapshot',
        payload: {
          paneId: 'p',
          cols: 80,
          rows: 24,
          grid: lines.map((l) => [run(l)]),
          scrollback: [],
          cursor: { row: 0, col: 0, visible: true },
          version: 1,
          displayOffset: 0,
          mouseReport: opts.mouseReport === true,
          sgrMouse: opts.mouseReport === true,
          altScreen: false,
        },
      }),
    })
  })
  // Flush the rAF frame coalescer inside act() instead of letting a real
  // rAF commit [data-abs-row="0"] outside act(), where waitFor can resolve
  // before passive effects (snapshotRef) finish syncing.
  flushAnimationFrames()
  expect(document.querySelector('[data-abs-row="0"]')).toBeTruthy()
  return document.querySelector('[data-terminal-container]') as HTMLElement
}

/** The text of every input frame the pane sent. */
function typed(): string[] {
  return h.sockets[0].sent
    .map((x) => JSON.parse(x) as { action?: string; text?: string })
    .filter((m) => m.action === 'input')
    .map((m) => m.text ?? '')
}

function rightClick(el: Element): MouseEvent {
  const ev = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, button: 2, clientX: 20, clientY: 20 })
  act(() => {
    el.dispatchEvent(ev)
  })
  return ev
}

function row(id: string): HTMLButtonElement {
  const el = document.querySelector(`[data-context-menu-item="${id}"]`)
  if (!el) throw new Error(`no menu row ${id}`)
  return el as HTMLButtonElement
}

/** Select `from..to` of row 0's text, as a drag would. */
function selectInRow0(from: number, to: number): void {
  const rowDiv = document.querySelector('[data-abs-row="0"]') as HTMLElement
  const walker = document.createTreeWalker(rowDiv, NodeFilter.SHOW_TEXT)
  const textNode = walker.nextNode() as Text
  const range = document.createRange()
  range.setStart(textNode, from)
  range.setEnd(textNode, to)
  const sel = window.getSelection() as Selection
  sel.removeAllRanges()
  sel.addRange(range)
}


function field(): HTMLTextAreaElement {
  const el = document.querySelector('[data-terminal-container] textarea')
  if (!el) throw new Error('no shadow input')
  return el as HTMLTextAreaElement
}

/** Every way the person can send, one after another. */
async function everyWayIn(pane: HTMLElement): Promise<void> {
  const f = field()
  act(() => f.focus())
  for (const key of ['Enter', 'a', 'Escape', 'ArrowUp', 'Tab']) {
    fireEvent.keyDown(f, { key })
    fireEvent.keyUp(f, { key })
  }
  fireEvent.keyDown(f, { key: 'c', ctrlKey: true })
  const paste = new Event('paste', { bubbles: true, cancelable: true }) as ClipboardEvent
  Object.defineProperty(paste, 'clipboardData', { value: { getData: () => 'pasted', files: [], items: [], types: ['text/plain'] } })
  act(() => {
    f.dispatchEvent(paste)
  })
  fireEvent.keyDown(f, { key: 'v', ctrlKey: true, shiftKey: true })
  fireEvent.compositionStart(f)
  f.value = 'ä'
  fireEvent.compositionEnd(f, { data: 'ä' })
  f.value = 'dictated'
  fireEvent.input(f, { data: 'dictated', inputType: 'insertText' })
  act(() => {
    pane.dispatchEvent(new CustomEvent('k2:terminal-write', { detail: { data: 'dropped' } }))
  })
  const target = pane.querySelector('[data-abs-row="0"]') as Element
  fireEvent.mouseDown(target, { button: 0, clientX: 20, clientY: 20 })
  fireEvent.mouseMove(window, { button: 0, buttons: 1, clientX: 40, clientY: 20 })
  fireEvent.mouseUp(window, { button: 0, clientX: 40, clientY: 20 })
  fireEvent.wheel(target, { deltaY: 400, clientX: 20, clientY: 20 })
  flushAnimationFrames()
  rightClick(target)
  const paste2 = document.querySelector('[data-context-menu-item="terminal-paste"]') as HTMLElement | null
  if (paste2) fireEvent.click(paste2)
  rightClick(target)
  const clear = document.querySelector('[data-context-menu-item="terminal-clear"]') as HTMLElement | null
  if (clear) fireEvent.click(clear)
  await act(async () => {
    await new Promise((r) => setTimeout(r, 50))
  })
}

describe('TerminalPane takesInput', () => {
  it('guard: shut, nothing the person does reaches the session', async () => {
    const pane = await readyPane(['hello world'], { mouseReport: true })
    await everyWayIn(pane)
    expect(typed()).toEqual([])
  })

  it('guard: the same ways, open, do reach it (so the shut test means something)', async () => {
    const pane = await readyPane(['hello world'], { mouseReport: true, open: true })
    await everyWayIn(pane)
    const t = typed()
    // Keys, Tab, arrows, Ctrl+C, IME, dictation, the paste event, the
    // clipboard read, a drop, the menu's Clear.
    for (const want of ['\r', 'a', '\x1b', '\x1b[A', '\t', '\x03', 'ä', 'dictated', 'pasted', 'echo pasted', 'dropped', '\x0c']) expect(t).toContain(want)
    expect(t.some((x) => x.startsWith('\x1b[<0;'))).toBe(true)
    expect(t.some((x) => x.startsWith('\x1b[<65;'))).toBe(true)
  })

  it('guard: shut, the menu offers no Paste and no Clear', async () => {
    const pane = await readyPane(['hello world'])
    rightClick(pane)
    expect(row('terminal-paste').getAttribute('aria-disabled')).toBe('true')
    expect(row('terminal-clear').getAttribute('aria-disabled')).toBe('true')
  })

  it('guard: a press while shut is not reported, nor its release after the gate opens', async () => {
    const pane = await readyPane(['hello world'], { mouseReport: true })
    const target = pane.querySelector('[data-abs-row="0"]') as Element
    fireEvent.mouseDown(target, { button: 0, clientX: 20, clientY: 20 })
    act(() => setGate(true))
    fireEvent.mouseUp(window, { button: 0, clientX: 20, clientY: 20 })
    expect(typed()).toEqual([])
    // The next press is the program's, whole.
    fireEvent.mouseDown(target, { button: 0, clientX: 20, clientY: 20 })
    fireEvent.mouseUp(window, { button: 0, clientX: 20, clientY: 20 })
    expect(typed().some((t) => t.startsWith('\x1b[<0;') && t.endsWith('M'))).toBe(true)
    expect(typed().some((t) => t.startsWith('\x1b[<0;') && t.endsWith('m'))).toBe(true)
  })

  it('guard: open, it types as any terminal (keys, paste, Clear)', async () => {
    const pane = await readyPane(['hello world'], { open: true })
    const f = field()
    act(() => f.focus())
    fireEvent.keyDown(f, { key: 'Enter' })
    fireEvent.keyDown(f, { key: 'Escape' })
    fireEvent.keyDown(f, { key: 'ArrowUp' })
    rightClick(pane)
    fireEvent.click(row('terminal-clear'))
    await waitFor(() => expect(typed()).toEqual(['\r', '\x1b', '\x1b[A', '\x0c']))
  })

  it('guard: shut from the first render: the box is a picture under its layer before anything else runs', () => {
    let seen: { inert: boolean; layer: boolean } | null = null
    // Looked at in the very commit that first draws it (a layout effect of
    // a sibling after it), before the pane's own effects have run.
    function Probe(): null {
      useLayoutEffect(() => {
        const box = document.querySelector('[data-terminal-container]')
        seen = { inert: box?.hasAttribute('inert') ?? false, layer: document.querySelector('[data-terminal-shut-layer]') !== null }
      }, [])
      return null
    }
    renderInRoom(
      room,
      <TabVisibilityContext.Provider value={true}>
        <TerminalPane terminalId="pg-first" cwd="/tmp/ws" takesInput={false} pictureWhenShut />
        <Probe />
      </TabVisibilityContext.Provider>,
    )
    expect(seen).toEqual({ inert: true, layer: true })
  })

  it('guard: every input frame in the pane is behind the gate', () => {
    const all = import.meta.glob('../**/*.{ts,tsx}', { query: '?raw', import: 'default', eager: true }) as Record<string, string>
    const src = all['./TerminalPane.tsx'] ?? ''
    expect(src.length).toBeGreaterThan(1000)
    // Every input frame put on the socket, however it is spaced or quoted.
    const sends = [...src.matchAll(/send\(\s*JSON\.stringify\(\s*\{\s*action:\s*['"]input['"]/g)].map((m) => m.index ?? 0)
    expect(sends.length).toBe(2)
    // sendInput asks the gate first.
    const send = src.indexOf('const sendInput = useCallback((text: string')
    expect(src.slice(send, send + 200)).toContain('if (!takesInputRef.current) return')
    expect(sends.filter((i) => i > send && i < send + 3000).length).toBe(1)
    // The reconnect's buffered input asks it too.
    const flush = sends.find((i) => i < send || i > send + 3000) ?? 0
    expect(src.slice(flush - 600, flush)).toContain('!takesInputRef.current')
    // Nothing else in the renderer sends an input frame of its own.
    expect(Object.keys(all).length).toBeGreaterThan(500)
    const others = Object.entries(all)
      .filter(([p]) => !/\.(test|mstest|wktest)\./.test(p) && !p.endsWith('/TerminalPane.tsx'))
      .filter(([, s]) => /action:\s*['"]input['"]/.test(s))
      .map(([p]) => p)
    expect(others).toEqual([])
  })
})

describe('TerminalPane takesInput: what began under the gate before', () => {
  it('guard: a clipboard read begun open, the gate shut and opened before it answers: nothing', async () => {
    let answer: (t: string) => void = () => undefined
    vi.mocked(readText).mockImplementationOnce(() => new Promise<string>((r) => (answer = r)))
    await readyPane(['hello world'], { open: true })
    act(() => field().focus())
    fireEvent.keyDown(field(), { key: 'v', ctrlKey: true, shiftKey: true })
    act(() => setGate(false))
    act(() => setGate(true))
    await act(async () => {
      answer('rm -rf\r')
      await new Promise((r) => setTimeout(r, 20))
    })
    expect(typed()).toEqual([])
  })

  it('guard: a drop the router took under another gate number: dropped; under this one: typed', async () => {
    const pane = await readyPane(['hello world'], { open: true })
    const n = Number(pane.getAttribute('data-input-epoch'))
    act(() => setGate(false))
    act(() => setGate(true))
    act(() => {
      pane.dispatchEvent(new CustomEvent('k2:terminal-write', { detail: { data: 'old', epoch: n } }))
    })
    expect(typed()).toEqual([])
    const now = Number(pane.getAttribute('data-input-epoch'))
    expect(now).not.toBe(n)
    act(() => {
      pane.dispatchEvent(new CustomEvent('k2:terminal-write', { detail: { data: 'new', epoch: now } }))
    })
    expect(typed()).toEqual(['new'])
  })

  it('guard: words being composed when the gate shuts: nothing of them later, no deletes, and the input after an orphan end sends nothing', async () => {
    await readyPane(['hello world'], { open: true })
    const f = field()
    act(() => f.focus())
    fireEvent.compositionStart(f)
    fireEvent.compositionUpdate(f, { data: 'ab' })
    const before = typed().length
    act(() => setGate(false))
    act(() => setGate(true))
    fireEvent.compositionUpdate(f, { data: 'abc' })
    f.value = 'abc'
    fireEvent.compositionEnd(f, { data: 'abc' })
    fireEvent.input(f, { data: 'abc', inputType: 'insertText' })
    expect(typed().slice(before)).toEqual([])
    expect(f.value).toBe('')
  })

  it('guard: open, its box focused again between two guesses: the whole sentence once, as typed', async () => {
    await readyPane(['hello world'], { open: true })
    const f = field()
    act(() => f.focus())
    fireEvent.compositionStart(f)
    fireEvent.compositionUpdate(f, { data: 'Hello' })
    act(() => {
      f.blur()
      f.focus()
    })
    fireEvent.compositionUpdate(f, { data: 'Hello world' })
    f.value = 'Hello world'
    fireEvent.compositionEnd(f, { data: 'Hello world' })
    fireEvent.input(f, { data: 'Hello world', inputType: 'insertFromComposition' })
    expect(typed()).toEqual(['Hello', '\x7f'.repeat(5), 'Hello world', '\x7f'.repeat(11), 'Hello world'])
  })

  it('guard: open, a key after its box is focused again mid-words: the key goes in at once, and their late end takes nothing back', async () => {
    await readyPane(['hello world'], { open: true })
    const f = field()
    act(() => f.focus())
    fireEvent.compositionStart(f)
    fireEvent.compositionUpdate(f, { data: 'Hello' })
    act(() => {
      f.blur()
      f.focus()
    })
    fireEvent.keyDown(f, { key: 'a' })
    fireEvent.compositionEnd(f, { data: 'Hello world' })
    fireEvent.input(f, { data: 'Hello world', inputType: 'insertFromComposition' })
    expect(typed()).toEqual(['Hello', 'a'])
  })

  it('guard: words paused by a refocus when the gate shuts: nothing of them later, no deletes', async () => {
    await readyPane(['hello world'], { open: true })
    const f = field()
    act(() => f.focus())
    fireEvent.compositionStart(f)
    fireEvent.compositionUpdate(f, { data: 'ab' })
    act(() => {
      f.blur()
      f.focus()
    })
    const before = typed().length
    act(() => setGate(false))
    act(() => setGate(true))
    fireEvent.compositionUpdate(f, { data: 'abc' })
    fireEvent.compositionEnd(f, { data: 'abc' })
    fireEvent.input(f, { data: 'abc', inputType: 'insertFromComposition' })
    expect(typed().slice(before)).toEqual([])
  })

  it('guard: wheel notches not sent yet when the gate shuts: never sent', async () => {
    const pane = await readyPane(['hello world'], { mouseReport: true, open: true })
    const target = pane.querySelector('[data-abs-row="0"]') as Element
    fireEvent.wheel(target, { deltaY: 400, clientX: 20, clientY: 20 })
    act(() => setGate(false))
    act(() => setGate(true))
    flushAnimationFrames()
    expect(typed().filter((t) => t.startsWith('\x1b[<65;'))).toEqual([])
  })

  it('guard: a drag the program is told about, the gate shut under it: no motion and no release', async () => {
    const pane = await readyPane(['hello world'], { mouseReport: true, open: true })
    const target = pane.querySelector('[data-abs-row="0"]') as Element
    fireEvent.mouseDown(target, { button: 0, clientX: 20, clientY: 20 })
    const pressed = typed().length
    act(() => setGate(false))
    act(() => setGate(true))
    fireEvent.mouseMove(window, { button: 0, buttons: 1, clientX: 60, clientY: 20 })
    flushAnimationFrames()
    fireEvent.mouseUp(window, { button: 0, clientX: 60, clientY: 20 })
    expect(typed().slice(pressed)).toEqual([])
  })

  it('guard: the menu opened under one gate, Paste or Clear picked under another: nothing', async () => {
    const pane = await readyPane(['hello world'], { open: true })
    rightClick(pane)
    act(() => setGate(false))
    act(() => setGate(true))
    fireEvent.click(row('terminal-clear'))
    rightClick(pane)
    act(() => setGate(false))
    act(() => setGate(true))
    fireEvent.click(row('terminal-paste'))
    await act(async () => {
      await new Promise((r) => setTimeout(r, 30))
    })
    expect(typed()).toEqual([])
  })
})

describe('TerminalPane: words being composed, and everything else sent to the terminal', () => {
  // The clipboard as the module mock has it, whatever an earlier test left queued on it.
  beforeEach(() => {
    vi.mocked(readText).mockReset()
    vi.mocked(readText).mockImplementation(async () => 'echo pasted')
  })
  const begin = (f: HTMLTextAreaElement, paused: boolean): void => {
    act(() => f.focus())
    fireEvent.compositionStart(f)
    fireEvent.compositionUpdate(f, { data: 'Hello' })
    if (!paused) return
    act(() => {
      f.blur()
      f.focus()
    })
  }
  const lateEnd = (f: HTMLTextAreaElement): void => {
    fireEvent.compositionUpdate(f, { data: 'Hello world' })
    f.value = 'Hello world'
    fireEvent.compositionEnd(f, { data: 'Hello world' })
    fireEvent.input(f, { data: 'Hello world', inputType: 'insertFromComposition' })
  }
  const wait = async (): Promise<void> => {
    await act(async () => {
      await new Promise((r) => setTimeout(r, 30))
    })
  }
  const others: Array<[string, string, (pane: HTMLElement) => Promise<void>]> = [
    ['the menu\'s Paste', 'echo pasted', async (pane) => {
      rightClick(pane)
      fireEvent.click(row('terminal-paste'))
      // The clipboard answers asynchronously: the paste is in before anything else happens.
      await waitFor(() => expect(typed()).toContain('echo pasted'))
    }],
    ['a drop', 'dropped', async (pane) => {
      act(() => {
        pane.dispatchEvent(new CustomEvent('k2:terminal-write', { detail: { data: 'dropped' } }))
      })
    }],
    ['the message box', 'ls\r', async () => {
      act(() => h.inject?.('ls\r'))
    }],
    ['the menu\'s Clear', '\x0c', async (pane) => {
      rightClick(pane)
      fireEvent.click(row('terminal-clear'))
    }],
  ]
  for (const paused of [true, false])
    for (const [way, text, send] of others)
      it(`guard: ${way} while the words are ${paused ? 'paused by a refocus' : 'still being composed'}: it stays whole; their late guess and end take nothing back and write nothing`, async () => {
        const pane = await readyPane(['hello world'], { open: true })
        const f = field()
        begin(f, paused)
        await send(pane)
        lateEnd(f)
        await wait()
        expect(typed()).toEqual(['Hello', text])
      })

  it('guard: the wheel and the pointer moving in between: the sentence whole and once', async () => {
    const pane = await readyPane(['hello world'], { mouseReport: true, open: true })
    const f = field()
    begin(f, false)
    const target = pane.querySelector('[data-abs-row="0"]') as Element
    fireEvent.wheel(target, { deltaY: 400, clientX: 20, clientY: 20 })
    flushAnimationFrames()
    fireEvent.mouseMove(target, { clientX: 40, clientY: 20 })
    lateEnd(f)
    const notches = typed().filter((t) => t.startsWith('\x1b[<65;'))
    expect(notches.length).toBeGreaterThan(0)
    expect(typed().filter((t) => !t.startsWith('\x1b['))).toEqual(['Hello', '\x7f'.repeat(5), 'Hello world', '\x7f'.repeat(11), 'Hello world'])
  })

  it('guard: a press reported to the program (it can move the cursor): the words end as written', async () => {
    const pane = await readyPane(['hello world'], { mouseReport: true, open: true })
    const f = field()
    begin(f, false)
    const target = pane.querySelector('[data-abs-row="0"]') as Element
    fireEvent.mouseDown(target, { button: 0, clientX: 20, clientY: 20 })
    lateEnd(f)
    expect(typed().filter((t) => t.includes('\x7f') || t.includes('world'))).toEqual([])
  })
})

describe('TerminalPane pictureWhenShut', () => {
  it('guard: shut, the box is inert under a clear layer of its own; open, neither', async () => {
    const pane = await readyPane(['hello world'], { picture: true })
    expect(pane.hasAttribute('inert')).toBe(true)
    const layer = document.querySelector('[data-terminal-shut-layer]')
    expect(layer).not.toBeNull()
    expect(pane.contains(layer)).toBe(false)
    act(() => setGate(true))
    expect(pane.hasAttribute('inert')).toBe(false)
    expect(document.querySelector('[data-terminal-shut-layer]')).toBeNull()
  })

  it('guard: no message box at all with composeBars off, from the first render', async () => {
    await readyPane(['hello world'], { picture: true, composeBars: false })
    expect(document.querySelector('[data-test-compose-bar]')).toBeNull()
    act(() => setGate(true))
    expect(document.querySelector('[data-test-compose-bar]')).toBeNull()
  })

  it('guard: only looked at, the session is not resized; let go, one claim with its size', async () => {
    await readyPane(['hello world'], { picture: true, sized: false })
    const frames = (): Array<{ action?: string; cols?: number }> => h.sockets[0].sent.map((x) => JSON.parse(x) as { action?: string; cols?: number })
    expect(frames().filter((m) => m.action === 'resize')).toEqual([])
    expect(frames().filter((m) => m.action === 'set_active' && m.cols !== undefined)).toEqual([])
    act(() => setGate(true))
    act(() => setSized(true))
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20))
    })
    const sized = frames().filter((m) => m.action === 'resize' || (m.action === 'set_active' && m.cols !== undefined))
    expect(sized.length).toBeGreaterThan(0)
  })
})

describe('TerminalPane claimOn: each choice of the person\'s claims the size', () => {
  const claims = (): number => h.sockets[0].sent.map((x) => JSON.parse(x) as { action?: string; active?: boolean; cols?: number }).filter((m) => m.action === 'set_active' && m.active === true && m.cols !== undefined).length

  it('guard: the second time too: chosen, shut (another viewer may size it meanwhile), chosen again: a claim with this pane\'s size goes out again', async () => {
    await readyPane(['hello world'], { picture: true, sized: true, claimOn: 0, claimHeld: false })
    // First choice: the gate opens, the cursor goes in.
    act(() => {
      setClaimOn(1)
      setClaimHeld(true)
      setGate(true)
    })
    act(() => field().focus())
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20))
    })
    const first = claims()
    expect(first).toBeGreaterThan(0)
    // Shut by itself (a new question, the app away): the picture drops the
    // cursor; time passes (another viewer may size the session meanwhile).
    act(() => setGate(false))
    act(() => field().blur())
    await act(async () => {
      await new Promise((r) => setTimeout(r, 1200))
    })
    // Chosen again: the click on the picture.
    act(() => {
      setClaimOn(2)
      setGate(true)
    })
    act(() => field().focus())
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20))
    })
    expect(claims()).toBeGreaterThan(first)
  })

  it('guard: the gate opening again by itself (no new choice) claims nothing new', async () => {
    await readyPane(['hello world'], { picture: true, sized: true, claimOn: 1, claimHeld: true, open: true })
    act(() => field().focus())
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20))
    })
    act(() => setGate(false))
    act(() => field().blur())
    await act(async () => {
      await new Promise((r) => setTimeout(r, 1200))
    })
    const before = claims()
    act(() => setGate(true))
    act(() => field().focus())
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20))
    })
    expect(claims()).toBe(before)
  })
})

describe('TerminalPane pictureWhenShut: the claim follows the person\'s choice', () => {
  const frames = (i = 0): Array<{ action?: string; active?: boolean; cols?: number }> =>
    (h.sockets[i]?.sent ?? []).map((x) => JSON.parse(x) as { action?: string; active?: boolean; cols?: number })
  const actives = (i = 0): boolean[] => frames(i).filter((m) => m.action === 'set_active').map((m) => m.active === true)
  const wait = (ms: number) => act(async () => {
    await new Promise((r) => setTimeout(r, ms))
  })

  it('guard: a picture never chosen claims nothing, not even to restore a claim this client made before', async () => {
    recordSentActive('s1', true)
    await readyPane(['hello world'], { picture: true, sized: true, claimHeld: false })
    act(() => field().focus())
    await wait(50)
    expect(actives().filter(Boolean)).toEqual([])
  })

  it('guard: chosen, it holds the claim through a pause (shut by itself) and lets it go when the choice ends', async () => {
    await readyPane(['hello world'], { picture: true, sized: true, claimHeld: false, claimOn: 0 })
    act(() => {
      setClaimOn(1)
      setClaimHeld(true)
      setGate(true)
    })
    await wait(30)
    expect(actives().at(-1)).toBe(true)
    const n = actives().length
    // A new question: shut for a moment, the choice still stands.
    act(() => setGate(false))
    act(() => field().blur())
    await wait(30)
    act(() => setGate(true))
    await wait(30)
    // Nothing more about the claim since it was made: no release in the pause.
    expect(actives().length).toBe(n)
    // The choice ends (another view, the window closed): let go.
    act(() => setClaimHeld(false))
    await wait(30)
    expect(actives().at(-1)).toBe(false)
  })

  it('guard: let go, nothing is handed to another pane: the session\'s other pane sends nothing by itself', async () => {
    renderInRoom(
      room,
      <TabVisibilityContext.Provider value={true}>
        <TerminalPane terminalId="pg-behind" cwd="/tmp/ws" />
        <Gated opts={{ picture: true, sized: true, claimHeld: true, open: true, claimOn: 1 }} />
      </TabVisibilityContext.Provider>,
    )
    await waitFor(() => expect(h.sockets.length).toBe(2))
    await wait(50)
    const behindClaims = (): number => actives(0).filter(Boolean).length
    const before = behindClaims()
    act(() => setClaimHeld(false))
    await wait(50)
    expect(actives(1).at(-1)).toBe(false)
    expect(behindClaims()).toBe(before)
  })

  const alt = (on: boolean): void => {
    h.focus.on = on
    act(() => h.focus.subs.forEach((fn) => fn({ isFocused: on })))
  }
  const resizes = (i = 0): number => frames(i).filter((m) => m.action === 'resize').length

  it('guard: a picture never chosen sends no size and no claim when the app comes back (alt-tab)', async () => {
    await readyPane(['hello world'], { picture: true, sized: true, claimHeld: false })
    await wait(30)
    const n = resizes()
    alt(false)
    await wait(30)
    alt(true)
    await wait(50)
    expect(resizes()).toBe(n)
    expect(actives().filter(Boolean)).toEqual([])
  })

  it('guard: chosen, coming back re-sends its size; with its size held again, coming back sends none', async () => {
    await readyPane(['hello world'], { picture: true, sized: true, claimHeld: false, claimOn: 0 })
    act(() => {
      setClaimOn(1)
      setClaimHeld(true)
      setGate(true)
    })
    await wait(30)
    expect(actives().at(-1)).toBe(true)
    let n = resizes()
    alt(false)
    await wait(30)
    alt(true)
    await wait(50)
    expect(resizes()).toBe(n + 1)
    // Held (as while only looked at): the return follows the same rule as every resize.
    act(() => setSized(false))
    await wait(30)
    n = resizes()
    alt(false)
    await wait(30)
    alt(true)
    await wait(50)
    expect(resizes()).toBe(n)
  })

  it('guard: a held picture with nothing to draw a second after it is ready asks once for a fresh screen', async () => {
    renderInRoom(
      room,
      <TabVisibilityContext.Provider value={true}>
        <Gated opts={{ picture: true, sized: false }} />
      </TabVisibilityContext.Provider>,
    )
    await waitFor(() => expect(h.sockets.length).toBe(1))
    await waitFor(() => expect(h.sockets[0].onmessage).toBeTruthy())
    await wait(1300)
    const asked = frames().some((m) => m.action === 'resync') || h.sockets.length > 1
    expect(asked).toBe(true)
  })
})
