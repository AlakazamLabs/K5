// @vitest-environment jsdom
// Desktop mode with "Sessions in the Thread" on too, fail loud:
//   - every tab the person has open can be reached: the agent sessions the
//     tab strip leaves out live in the Chat window (one body each, mounted
//     once, swapped by the Sessions pane or tray); every other tab (a plain
//     terminal, a file, a browser, an "Open as a tab" session, a split
//     column's tab) is a window as before, reachable from the dock with or
//     without a saved place;
//   - a hidden session is no window, no dock item, no strip tab and no
//     count, and nothing is ever written for its saved window;
//   - whatever asks for a hidden session's window (the active tab, the dock,
//     a link that makes its tab active) brings the Chat window up showing it;
//   - a session waiting on the person lights the Chat app in the dock while
//     the Chat window isn't in front;
//   - with only one of the two switches on, everything is as it was.

import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render } from '@testing-library/react'
import { useContext, useEffect } from 'react'
import { createStore, useStore } from 'zustand'

const mounts = new Map<string, number>()
const unmounts = new Map<string, number>()
vi.mock('@/components/PaneLayout/PaneLayout', async () => {
  const ctx = await import('@/contexts/TabVisibilityContext')
  return {
    PaneLayout: ({ tabId }: { tabId: string }) => {
      const visible = useContext(ctx.TabVisibilityContext)
      useEffect(() => {
        mounts.set(tabId, (mounts.get(tabId) ?? 0) + 1)
        return () => void unmounts.set(tabId, (unmounts.get(tabId) ?? 0) + 1)
      }, [tabId])
      return <div data-body={tabId} data-visible={String(visible)} />
    },
  }
})
vi.mock('@/components/Terminal/backgroundTabs', () => ({ useBackgroundTabLoad: () => () => true }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: { getState: () => ({ keybindings: {} }) } }))
vi.mock('@/stores/panels', () => {
  let hooks: unknown = null
  return { setDesktopDrawers: (x: unknown) => void (hooks = x), desktopDrawerHooks: () => hooks }
})
vi.mock('@/components/FileTree/FileTree', () => ({ default: () => null }))
vi.mock('@/components/AgentPanel/AgentPanel', () => ({ default: () => null }))
vi.mock('@/components/ChatHistory/ChatHistory', () => ({ default: () => null }))
vi.mock('@/components/WorkspacePanel/WorkspacePanel', () => ({ default: () => null }))
vi.mock('@/lib/desktop-chrome', async (orig) => ({ ...(await orig<typeof import('@/lib/desktop-chrome')>()), isMacPlatform: () => true }))
vi.mock('@/components/AgentPane/useAgentDisplayName', () => ({ useAgentDisplayName: () => 'website' }))
vi.mock('@/components/TabBar/TabBar', () => ({ buildPlusMenuItems: () => [] }))
vi.mock('@/stores/presets', () => ({ usePresetsStore: { getState: () => ({ presets: [], presetsLoaded: true }) } }))
vi.mock('@/stores/git-changes', () => ({ cachedChangesMenuState: () => undefined }))
vi.mock('@/stores/session-roster', async (orig) => ({
  ...(await orig<typeof import('@/stores/session-roster')>()),
  attachSessionRoster: () => () => {},
  refreshSessionRoster: async () => {},
}))
// The Sessions layer itself has its own tests: here, where it is mounted and
// what it is told.
vi.mock('@/components/SessionsPane/SessionsDock', () => ({
  SessionsDock: (p: { chatActive: boolean; bodyTabId: string | null; shownName: string | null }) => (
    <div data-sessions-dock-stub="" data-chat-active={String(p.chatActive)} data-body-tab={p.bodyTabId ?? ''} data-shown-name={p.shownName ?? ''} />
  ),
}))

import type { Item as PaneItem, Tab } from '@/stores/tabs-types'
import type { RosterRow } from '@/stores/session-roster'
import type { ScopeActivity } from '@/stores/activity'
import type { ActivityRow } from '@/stores/session-events'

interface FakeTabs {
  tabs: Tab[]
  extraGroups: Array<{ tabs: Tab[]; activeTabId: string | null }>
  activeTabId: string | null
  activeGroupIndex: number
  activeWorkspaceKey: string
  setActiveTab: (id: string) => void
  setActiveGroup: (i: number) => void
  setActiveTabInGroup: (g: number, id: string) => void
  removeTab: (id: string) => void
  removeTabFromGroup: (g: number, id: string) => void
}
const tabsStore = createStore<FakeTabs>((set) => ({
  tabs: [],
  extraGroups: [],
  activeTabId: null,
  activeGroupIndex: 0,
  activeWorkspaceKey: 'p-website:w-1',
  setActiveTab: (id) => set({ activeTabId: id }),
  setActiveGroup: (i) => set({ activeGroupIndex: i }),
  setActiveTabInGroup: (g, id) =>
    set((s) => (g === 0 ? { activeTabId: id } : { extraGroups: s.extraGroups.map((x, i) => (i === g - 1 ? { ...x, activeTabId: id } : x)) })),
  removeTab: () => {},
  removeTabFromGroup: () => {},
}))
const projectsStore = createStore<{ projects: unknown[] }>(() => ({ projects: [] }))
const activityStore = createStore<ScopeActivity>(
  () => ({ rows: new Map(), unseenDone: new Map(), supported: true, skewMs: 0, instanceId: null, seq: 1, workspaces: new Map() }) as unknown as ScopeActivity,
)
const room = {
  key: 'room-website',
  isPrimary: true,
  scope: { id: 'primary', hostKey: 'local', isPrimary: true, serverSupports: () => false },
  tabs: tabsStore,
  projects: projectsStore,
  activityView: activityStore,
  cwd: () => '/work/website',
}
vi.mock('@/components/Room/RoomContext', () => ({
  useRoom: () => room,
  useOptionalRoom: () => room,
  useRoomTabs: <T,>(sel: (s: FakeTabs) => T) => useStore(tabsStore, sel),
  useRoomProjects: <T,>(sel: (p: unknown[]) => T) => useStore(projectsStore, (s) => sel(s.projects)),
}))

import { DesktopWindows } from './DesktopWindows'
import { DesktopDock } from './DesktopDock'
import { DesktopTabStrip } from './DesktopTabStrip'
import { usePageViewStore } from '@/stores/page-view'
import { memoryDesktopBackend, setDesktopBackend, useDesktopModeStore, useDesktopState } from '@/stores/desktop-mode'
import { useDesktopStackingStore } from '@/stores/desktop-stacking'
import { emptyDesktopState, type DesktopOp, type DesktopState } from '@/lib/desktop-mode/types'
import { minimiseWindow, showWindow, toggleFill } from '@/lib/desktop-mode/window-actions'
import { desktopDockActions } from '@/lib/desktop-mode/dock-actions'
import { useSessionRosterStore, rosterKey } from '@/stores/session-roster'
import { setSessionsViewing, useSessionsPrefsStore, sessionsViewing } from '@/stores/sessions-in-thread-prefs'
import { useSessionsStrip } from '@/components/SessionsPane/useSessionsInThread'
import { useSessionsBody } from '@/components/SessionsPane/useSessionsBody'
import { hiddenSessionsOf, sessionOfHiddenTab } from '@/lib/sessions-in-thread'
import { NEW_SESSION_GRACE_MS, ROSTER_WAIT_MS } from '@/lib/desktop-mode/desktop-sessions'
import { __resetDesktopSessionsForTests } from './useDesktopSessions'

const KEY = 'primary|p-website:w-1'
const ctx = { room: room as never, key: KEY }
const size = { w: 1200, h: 800 }

// ── Fixtures ─────────────────────────────────────────────────────────────

function tab(id: string, items: PaneItem[], over: Partial<Tab> = {}): Tab {
  const pgId = (items[0]?.data as { terminalId?: string })?.terminalId ?? `pg-${id}`
  return { id, title: id, mosaicTree: pgId, paneGroups: new Map([[pgId, { id: pgId, items, activeItemIndex: 0 }]]), ...over } as Tab
}
const agentTerm = (pg: string): PaneItem => ({ id: `item-${pg}`, type: 'terminal', data: { terminalId: pg, cwd: '/work/website', command: 'claude' } }) as PaneItem
const shellTerm = (pg: string): PaneItem => ({ id: `item-${pg}`, type: 'terminal', data: { terminalId: pg, cwd: '/work/website', command: 'zsh' } }) as PaneItem
const fileItem = (id: string): PaneItem => ({ id, type: 'file-viewer', data: { filePath: '/work/website/README.md' } }) as PaneItem
const browserItem = (id: string): PaneItem => ({ id, type: 'browser', data: { url: 'https://example.k2.dev' } }) as PaneItem

const CHAT = tab('chat', [{ id: 'agent-chat', type: 'agent', data: { section: 'chat', agentName: 'p-website' } } as PaneItem], { title: 'Chat', isSystemAgent: true })
/** A sidecar with a saved window. */
const S1 = tab('s1', [agentTerm('pg1')], { title: 'reviewer' })
/** A sidecar with no saved window (an agent opened it). */
const S2 = tab('s2', [agentTerm('pg2')], { title: 'tests' })
/** A worktree session, no saved window. */
const S3 = tab('s3', [agentTerm('pg3')], { title: 'fix-nav' })
/** A session the person opened as a tab: stays a window. */
const S4 = tab('s4', [agentTerm('pg4')], { title: 'docs', asTab: true })
/** A plain terminal with no saved window. */
const T1 = tab('t1', [shellTerm('pg9')], { title: 'Shell' })
const F1 = tab('f1', [fileItem('file-1')], { title: 'README.md' })
/** A browser in a split column. */
const B1 = tab('b1', [browserItem('browser-1')], { title: 'Docs' })

const MAIN = [CHAT, S1, S2, S3, S4, T1, F1]
const SESSION_IDS = ['s1', 's2', 's3']
const EVERY_TAB = ['chat', 's1', 's2', 's3', 's4', 't1', 'f1', 'b1']

function rosterRow(over: Partial<RosterRow>): RosterRow {
  return {
    address: null, handle: null, role: 'sidecar', cli: 'claude', preset: 'claude', state: 'idle', lastActiveAt: null,
    title: null, brief: null, conversationId: null, sessionId: null, agentName: 'tab-x', paneGroupId: null,
    worktree: null, branch: null, openedBy: null, attached: false, you: false, ...over,
  }
}
const ROWS = [
  rosterRow({ role: 'main', agentName: 'p-website' }),
  rosterRow({ agentName: 'tab-pg1', paneGroupId: 'pg1', handle: 'reviewer' }),
  rosterRow({ agentName: 'tab-pg2', paneGroupId: 'pg2', handle: 'tests' }),
  rosterRow({ agentName: 'tab-pg3', paneGroupId: 'pg3', role: 'worktree', handle: 'fix-nav' }),
  rosterRow({ agentName: 'tab-pg4', paneGroupId: 'pg4', handle: 'docs' }),
]

/** The saved layout: the Chat window, the file, and one sidecar's window
 *  from before the switch was on. The rest wait in the background. */
function savedLayout(): DesktopState {
  return {
    ...emptyDesktopState(),
    windows: { chat: { r: [0.05, 0.05, 0.6, 0.8] }, f1: { r: [0.5, 0.1, 0.45, 0.6] }, s1: { r: [0.3, 0.3, 0.4, 0.5] } },
  }
}

const sent: DesktopOp[] = []
/** Every op with the desktop it went to. */
const sentTo: Array<[string, DesktopOp]> = []

function setSwitches(desktop: boolean, sessions: boolean): void {
  projectsStore.setState({
    projects: [{ id: 'p-website', path: '/work/website', name: 'website', workspaces: [{ id: 'w-1', worktreePath: null }], sessionsInThread: sessions ? 1 : 0, desktopMode: desktop ? 1 : 0 }],
  })
}

function seedRoster(loaded = true): void {
  useSessionRosterStore.setState({
    byKey: { [rosterKey(room.scope, 'p-website')]: { loaded, error: null, rows: loaded ? ROWS : [], ended: [], sidecars: null } },
  })
}

beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe(): void {}
    disconnect(): void {}
  } as unknown as typeof ResizeObserver
  Object.defineProperty(HTMLElement.prototype, 'clientWidth', { configurable: true, get: () => size.w })
  Object.defineProperty(HTMLElement.prototype, 'clientHeight', { configurable: true, get: () => size.h })
  const mem = new Map<string, string>()
  globalThis.localStorage = {
    getItem: (k: string) => mem.get(k) ?? null,
    setItem: (k: string, v: string) => void mem.set(k, v),
    removeItem: (k: string) => void mem.delete(k),
    clear: () => mem.clear(),
    key: () => null,
    length: 0,
  } as Storage
  HTMLElement.prototype.setPointerCapture = () => {}
  HTMLElement.prototype.releasePointerCapture = () => {}
})

beforeEach(() => {
  mounts.clear()
  unmounts.clear()
  sent.length = 0
  sentTo.length = 0
  __resetDesktopSessionsForTests()
  localStorage.clear()
  useSessionsPrefsStore.setState({ viewing: {}, minimized: {} })
  usePageViewStore.setState({ page: 'agents' })
  const mem = memoryDesktopBackend()
  setDesktopBackend({
    load: mem.load,
    apply: async (key, target, ops) => {
      sent.push(...ops)
      for (const o of ops) sentTo.push([key, o])
      return mem.apply(key, target, ops)
    },
  })
  useDesktopModeStore.setState({ desktops: { [KEY]: { state: savedLayout(), revision: 0 } } })
  useDesktopStackingStore.setState({ stacks: {} })
  activityStore.setState({ rows: new Map() } as Partial<ScopeActivity>)
  tabsStore.setState({ tabs: MAIN, extraGroups: [{ tabs: [B1], activeTabId: 'b1' }], activeTabId: 'chat', activeGroupIndex: 0, activeWorkspaceKey: 'p-website:w-1' })
  setSwitches(true, true)
  seedRoster()
})

afterEach(() => cleanup())

// ── Reading the screen ───────────────────────────────────────────────────

const frame = (c: ParentNode, id: string): HTMLElement | null => c.querySelector(`[data-desktop-window="${id}"]`)
const frameIds = (c: ParentNode): string[] => Array.from(c.querySelectorAll<HTMLElement>('[data-desktop-window]'), (el) => el.getAttribute('data-desktop-window')!)
const chatBody = (c: ParentNode): HTMLElement | null => frame(c, 'chat')?.querySelector('[data-desktop-chat-body]') ?? null
const bodyIn = (el: ParentNode | null, id: string): HTMLElement | null => el?.querySelector(`[data-body="${id}"]`) ?? null
const shownSwapped = (c: ParentNode): string | null => chatBody(c)?.querySelector<HTMLElement>('[data-sessions-swapped]')?.getAttribute('data-tab-id') ?? null

/** The desktop's store key, from the workspace on screen (as the canvas
 *  and the bottom bar derive it). */
const useLiveKey = (): string => `primary|${useStore(tabsStore, (s) => s.activeWorkspaceKey)}`

/** The dock as the bottom bar binds it: the live layout. */
function DockLive(): React.JSX.Element {
  const key = useLiveKey()
  const state = useDesktopState(key)
  return <DesktopDock room={room as never} storeKey={key} state={state} shown motion="none" dockRef={{ current: null }} onPin={() => {}} onMenu={() => {}} onEscape={() => {}} />
}

function WindowsLive({ onCount }: { onCount: (n: number) => void }): React.JSX.Element {
  return <DesktopWindows desktopKey={useLiveKey()} rootPath="/work/website" onCount={onCount} />
}

function renderDesktop(): { c: HTMLElement; counts: number[] } {
  const counts: number[] = []
  const r = render(
    <>
      <WindowsLive onCount={(n) => void counts.push(n)} />
      <DockLive />
    </>,
  )
  return { c: r.container, counts }
}

/** Every window the dock can bring up: each app's windows, as its menu
 *  lists them (`dockModel` through the dock's own labels). */
function dockWindowCount(c: ParentNode, kind: string): number {
  const label = c.querySelector(`[data-dock-app="${kind}"]`)?.getAttribute('aria-label') ?? ''
  const m = label.match(/(\d+) windows?/)
  return m ? Number(m[1]) : 0
}

const view = (agent: string | null): void => act(() => setSessionsViewing(room.scope as never, 'p-website', agent))

// ── Both switches on ─────────────────────────────────────────────────────

describe('Desktop mode with Sessions in the Thread: every open tab can be reached', () => {
  it('guard: the hidden sessions live in the Chat window, each once, and the Sessions pane or tray swaps each in', () => {
    const { c } = renderDesktop()
    const body = chatBody(c)
    expect(body).not.toBeNull()
    // Every session's body is in the Chat window: those with a saved window
    // and those without.
    for (const id of SESSION_IDS) expect(bodyIn(body, id), id).not.toBeNull()
    // The Chat window holds the Sessions layer, told the Chat is on screen.
    const dock = frame(c, 'chat')!.querySelector('[data-sessions-dock-stub]')!
    expect(dock.getAttribute('data-chat-active')).toBe('true')
    expect(bodyIn(body, 'chat')!.getAttribute('data-visible')).toBe('true')
    // A pick in the pane or tray (it sets the session viewed) swaps it in.
    for (const [id, agent] of [['s1', 'tab-pg1'], ['s2', 'tab-pg2'], ['s3', 'tab-pg3']] as const) {
      view(agent)
      expect(shownSwapped(c), id).toBe(id)
      expect(bodyIn(body, id)!.getAttribute('data-visible')).toBe('true')
      expect(bodyIn(body, 'chat')!.getAttribute('data-visible')).toBe('false')
    }
    view(null)
    expect(shownSwapped(c)).toBeNull()
    // Mounted once each, and never twice anywhere.
    for (const id of EVERY_TAB) expect(c.querySelectorAll(`[data-body="${id}"]`).length, id).toBeLessThanOrEqual(1)
    for (const id of SESSION_IDS) expect(mounts.get(id), id).toBe(1)
  })

  it('guard: a plain terminal, a file, a browser and an "Open as a tab" session stay windows, reachable from the dock with or without a saved place', () => {
    const { c } = renderDesktop()
    for (const id of ['chat', 's4', 't1', 'f1', 'b1']) expect(frame(c, id), id).not.toBeNull()
    for (const id of SESSION_IDS) expect(frame(c, id), id).toBeNull()
    // The dock lists them all (t1 and s4 wait in the background); the
    // sessions in the Chat window aren't counted anywhere.
    expect(dockWindowCount(c, 'chat')).toBe(1)
    expect(dockWindowCount(c, 'terminal')).toBe(2)
    expect(dockWindowCount(c, 'file')).toBe(1)
    expect(dockWindowCount(c, 'browser')).toBe(1)
    // Ones waiting in the background come up from the dock.
    act(() => desktopDockActions().showWindow(ctx, 't1'))
    act(() => desktopDockActions().showWindow(ctx, 's4'))
    act(() => desktopDockActions().showWindow(ctx, 'b1'))
    const windows = useDesktopModeStore.getState().desktops[KEY].state.windows
    for (const id of ['t1', 's4', 'b1']) expect(windows[id], id).toBeDefined()
    expect(useDesktopStackingStore.getState().get(KEY).focused).toBe('b1')
    expect(bodyIn(frame(c, 's4'), 's4')).not.toBeNull()
  })

  it('guard: no window, strip tab, stacking entry or count for a hidden session', () => {
    size.w = 1200
    const { c, counts } = renderDesktop()
    expect(frameIds(c).filter((id) => SESSION_IDS.includes(id))).toEqual([])
    expect(useDesktopStackingStore.getState().get(KEY).order.filter((id) => SESSION_IDS.includes(id))).toEqual([])
    // Drawn: the Chat window and the file (s1's saved window is not drawn).
    expect(counts[counts.length - 1]).toBe(2)
    cleanup()
    const strip = render(<DesktopTabStrip />).container
    const stripIds = Array.from(strip.querySelectorAll('[data-desktop-strip-tab]'), (el) => el.getAttribute('data-desktop-strip-tab'))
    expect(stripIds).toEqual(['chat', 's4', 't1', 'f1', 'b1'])
  })

  it("guard: a hidden session's saved window is never written, whatever asks for it", () => {
    const before = useDesktopModeStore.getState().desktops[KEY].state.windows.s1
    const { c } = renderDesktop()
    // Its tab made active (a notification, a link, a key): the Chat window
    // comes up showing it.
    act(() => tabsStore.getState().setActiveTab('s2'))
    expect(tabsStore.getState().activeTabId).toBe('chat')
    expect(sessionsViewing(room.scope as never, 'p-website')).toBe('tab-pg2')
    expect(shownSwapped(c)).toBe('s2')
    expect(useDesktopStackingStore.getState().get(KEY).focused).toBe('chat')
    // A window asked for directly (the dock's path, any other caller).
    act(() => showWindow(ctx, 's1'))
    expect(sessionsViewing(room.scope as never, 'p-website')).toBe('tab-pg1')
    expect(shownSwapped(c)).toBe('s1')
    act(() => showWindow(ctx, 's3'))
    expect(shownSwapped(c)).toBe('s3')
    // Nothing sent for any session; s1's window is as it was.
    expect(sent.filter((o) => 'id' in o && SESSION_IDS.includes(o.id))).toEqual([])
    const windows = useDesktopModeStore.getState().desktops[KEY].state.windows
    expect(windows.s1).toEqual(before)
    expect(windows.s2).toBeUndefined()
    expect(windows.s3).toBeUndefined()
  })

  it('guard: the Chat window minimised: a session asked for brings it back showing that session', () => {
    const { c } = renderDesktop()
    act(() => minimiseWindow(ctx, 'chat'))
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat.min).toBe(true)
    act(() => tabsStore.getState().setActiveTab('s3'))
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat.min).toBeUndefined()
    expect(shownSwapped(c)).toBe('s3')
  })

  it('guard: no session body unmounts while it runs: swaps, raising other windows and minimising the Chat window keep them', () => {
    const { c } = renderDesktop()
    view('tab-pg1')
    view('tab-pg2')
    act(() => showWindow(ctx, 'f1'))
    act(() => minimiseWindow(ctx, 'chat'))
    act(() => showWindow(ctx, 'chat'))
    view(null)
    for (const id of [...SESSION_IDS, 'chat']) {
      expect(unmounts.get(id) ?? 0, id).toBe(0)
      expect(mounts.get(id), id).toBe(1)
    }
    // The Chat window shows its own body again, and focusing another window
    // never changes what it shows.
    act(() => showWindow(ctx, 'f1'))
    expect(bodyIn(chatBody(c), 'chat')!.getAttribute('data-visible')).toBe('true')
  })

  it("guard: before the session list's first answer, a session is in the Chat window at once: no blank window, no dock or strip entry, nothing sent; the answer moves nothing", () => {
    seedRoster(false)
    const { c } = renderDesktop()
    for (const id of SESSION_IDS) {
      expect(frame(c, id), id).toBeNull()
      expect(bodyIn(chatBody(c), id), id).not.toBeNull()
    }
    // Files, browsers and plain terminals are windows at once, with bodies.
    for (const id of ['t1', 'f1', 'b1']) expect(bodyIn(frame(c, id), id), id).not.toBeNull()
    expect(dockWindowCount(c, 'terminal')).toBe(2)
    // Asked for from the dock or a strip meanwhile: the Chat window, nothing sent for it.
    act(() => showWindow(ctx, 's2'))
    act(() => desktopDockActions().showWindow(ctx, 's1'))
    expect(sent.filter((o) => 'id' in o && SESSION_IDS.includes(o.id))).toEqual([])
    expect(shownSwapped(c)).toBe('s1')
    // The answer comes: nothing moves, nothing remounts.
    act(() => seedRoster(true))
    for (const id of SESSION_IDS) {
      expect(frame(c, id), id).toBeNull()
      expect(mounts.get(id), id).toBe(1)
      expect(unmounts.get(id) ?? 0, id).toBe(0)
    }
  })

  it('guard: a session list that never answers: past the wait, every tab is a window and reachable (the Chat window would have no rows to reach them by)', () => {
    vi.useFakeTimers()
    try {
      seedRoster(false)
      const { c } = renderDesktop()
      act(() => void vi.advanceTimersByTime(ROSTER_WAIT_MS))
      for (const id of EVERY_TAB) expect(frame(c, id), id).not.toBeNull()
      for (const id of EVERY_TAB) expect(bodyIn(c, id), id).not.toBeNull()
      expect(dockWindowCount(c, 'terminal')).toBe(5)
      expect(sent.filter((o) => 'id' in o && SESSION_IDS.includes(o.id))).toEqual([])
    } finally {
      vi.useRealTimers()
    }
  })

  it('guard: a session started now (its tab active before the list knows it) mounts once in the Chat window and shows there; nothing is placed for it', () => {
    const { c } = renderDesktop()
    const S5 = tab('s5', [agentTerm('pg5')], { title: 'new helper' })
    act(() => tabsStore.setState({ tabs: [...MAIN, S5], activeTabId: 's5' }))
    expect(frame(c, 's5')).toBeNull()
    expect(bodyIn(chatBody(c), 's5')).not.toBeNull()
    expect(tabsStore.getState().activeTabId).toBe('chat')
    expect(sessionsViewing(room.scope as never, 'p-website')).toBe('tab-pg5')
    expect(shownSwapped(c)).toBe('s5')
    // The list catches up: nothing moves.
    act(() =>
      useSessionRosterStore.setState({
        byKey: { [rosterKey(room.scope, 'p-website')]: { loaded: true, error: null, rows: [...ROWS, rosterRow({ agentName: 'tab-pg5', paneGroupId: 'pg5', handle: 'new helper' })], ended: [], sidecars: null } },
      }),
    )
    expect(shownSwapped(c)).toBe('s5')
    expect(mounts.get('s5')).toBe(1)
    expect(unmounts.get('s5') ?? 0).toBe(0)
    // Nothing went to the server for it.
    expect(sent.filter((o) => 'id' in o && o.id === 's5')).toEqual([])
  })

  it("guard: an agent tab the list never names is a window once it has answered (a new one after its grace), so it isn't stranded", () => {
    vi.useFakeTimers()
    try {
      const S7 = tab('s7', [agentTerm('pg7')], { title: 'stranger' })
      tabsStore.setState({ tabs: [...MAIN, S7] })
      const { c } = renderDesktop()
      // There before the answer and not named: a window.
      expect(frame(c, 's7')).not.toBeNull()
      // A new one: in the Chat window for its grace, then a window.
      const S8 = tab('s8', [agentTerm('pg8')], { title: 'late' })
      act(() => tabsStore.setState({ tabs: [...MAIN, S7, S8] }))
      expect(frame(c, 's8')).toBeNull()
      act(() => void vi.advanceTimersByTime(NEW_SESSION_GRACE_MS + 10))
      expect(frame(c, 's8')).not.toBeNull()
    } finally {
      vi.useRealTimers()
    }
  })

  it("guard: opened cold (the saved layout not loaded yet) with a session's tab active: nothing is sent before the layout is there, and the Chat window keeps its saved place", () => {
    useDesktopModeStore.setState({ desktops: {} })
    tabsStore.setState({ activeTabId: 's2' })
    const { c } = renderDesktop()
    expect(tabsStore.getState().activeTabId).toBe('chat')
    expect(sent).toEqual([])
    // The layout arrives: the Chat window comes up where it was saved.
    act(() => useDesktopModeStore.setState({ desktops: { [KEY]: { state: savedLayout(), revision: 1 } } }))
    expect(sent.filter((o) => o.op === 'place')).toEqual([])
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat).toEqual(savedLayout().windows.chat)
    expect(useDesktopStackingStore.getState().get(KEY).focused).toBe('chat')
    expect(shownSwapped(c)).toBe('s2')
  })

  it("guard: switching to another workspace of the same project: the one left behind sends nothing to its desktop", () => {
    renderDesktop()
    act(() => minimiseWindow(ctx, 'chat'))
    sentTo.length = 0
    // Another workspace (a worktree) of the same project comes in at once,
    // with one of the project's sessions active.
    const CHAT2 = tab('chat-2', [{ id: 'agent-chat-2', type: 'agent', data: { section: 'chat', agentName: 'p-website' } } as PaneItem], { title: 'Chat', isSystemAgent: true })
    const S1B = tab('s1b', [agentTerm('pg1')], { title: 'reviewer' })
    act(() => tabsStore.setState({ activeWorkspaceKey: 'p-website:w-2', tabs: [CHAT2, S1B], activeTabId: 's1b', extraGroups: [] }))
    expect(sentTo.filter(([key]) => key === KEY)).toEqual([])
  })

  it('guard: the tabs arrive after the session list (a workspace still loading): none of them counts as just opened', () => {
    tabsStore.setState({ tabs: [], extraGroups: [], activeTabId: null })
    const { c } = renderDesktop()
    const S7 = tab('s7', [agentTerm('pg7')], { title: 'stranger' })
    act(() => tabsStore.setState({ tabs: [...MAIN, S7], extraGroups: [{ tabs: [B1], activeTabId: 'b1' }], activeTabId: 'chat' }))
    // Not named by the list and there from the start: a window at once.
    expect(frame(c, 's7')).not.toBeNull()
    for (const id of SESSION_IDS) expect(bodyIn(chatBody(c), id), id).not.toBeNull()
  })

  it("guard: to a workspace whose session list is already kept (another workspace of the project loaded it): its tabs, arriving after its key, are where they belong at once", () => {
    const { c } = renderDesktop()
    // Another workspace (a worktree) of the same project: the project's
    // list stays loaded; the workspace's tabs come after its key.
    act(() => tabsStore.setState({ activeWorkspaceKey: 'p-website:w-2', tabs: [], extraGroups: [], activeTabId: null }))
    const CHAT2 = tab('chat-2', [{ id: 'agent-chat-2', type: 'agent', data: { section: 'chat', agentName: 'p-website' } } as PaneItem], { title: 'Chat', isSystemAgent: true })
    const S1B = tab('s1b', [agentTerm('pg1')], { title: 'reviewer' })
    const S7B = tab('s7b', [agentTerm('pg7')], { title: 'stranger' })
    act(() => tabsStore.setState({ tabs: [CHAT2, S1B, S7B], activeTabId: 'chat-2' }))
    // Named by the list: in the Chat window. Not named: a window at once.
    expect(frame(c, 's1b')).toBeNull()
    expect(frame(c, 's7b')).not.toBeNull()
  })

  it("guard: a session the list doesn't name yet, made active while another column has focus, still lands in the Chat window", () => {
    tabsStore.setState({ activeGroupIndex: 1 })
    renderDesktop()
    const S5 = tab('s5', [agentTerm('pg5')], { title: 'new helper' })
    act(() => tabsStore.setState({ tabs: [...MAIN, S5] }))
    act(() => tabsStore.getState().setActiveTab('s5'))
    expect(tabsStore.getState().activeTabId).toBe('chat')
    expect(sessionsViewing(room.scope as never, 'p-website')).toBe('tab-pg5')
    expect(sent.filter((o) => 'id' in o && o.id === 's5')).toEqual([])
  })

  it("guard: the grace for a tab the list doesn't name is short (a new tab is a window within the session list's own wait)", () => {
    vi.useFakeTimers()
    try {
      const { c } = renderDesktop()
      const S8 = tab('s8', [agentTerm('pg8')], { title: 'late' })
      act(() => tabsStore.setState({ tabs: [...MAIN, S8] }))
      expect(frame(c, 's8')).toBeNull()
      act(() => void vi.advanceTimersByTime(ROSTER_WAIT_MS + 100))
      expect(frame(c, 's8')).not.toBeNull()
    } finally {
      vi.useRealTimers()
    }
  })

  it('guard: the tab the person is looking at in the Chat window, if it leaves it, comes up as a window in front, never out of sight', () => {
    vi.useFakeTimers()
    try {
      const { c } = renderDesktop()
      const S8 = tab('s8', [agentTerm('pg8')], { title: 'late' })
      act(() => tabsStore.setState({ tabs: [...MAIN, S8], activeTabId: 's8' }))
      expect(shownSwapped(c)).toBe('s8')
      act(() => void vi.advanceTimersByTime(NEW_SESSION_GRACE_MS + 100))
      expect(frame(c, 's8')).not.toBeNull()
      expect(useDesktopModeStore.getState().desktops[KEY].state.windows.s8).toBeDefined()
      expect(useDesktopStackingStore.getState().get(KEY).focused).toBe('s8')
      expect(bodyIn(frame(c, 's8'), 's8')!.getAttribute('data-visible')).toBe('true')
    } finally {
      vi.useRealTimers()
    }
  })

  it('guard: at every step (before the list, its first answer, a grace, the end of a grace, an error), every open tab is in the Chat window, a window or in the dock', () => {
    vi.useFakeTimers()
    try {
      seedRoster(false)
      const { c } = renderDesktop()
      const check = (step: string): void => {
        const open = [...tabsStore.getState().tabs, ...tabsStore.getState().extraGroups.flatMap((g) => g.tabs)].map((t) => t.id)
        const inChat = new Set(Array.from(chatBody(c)?.querySelectorAll<HTMLElement>('[data-tab-id]') ?? [], (el) => el.getAttribute('data-tab-id')!))
        const windows = frameIds(c)
        const listed = ['chat', 'terminal', 'file', 'browser'].reduce((n, k) => n + dockWindowCount(c, k), 0)
        expect(listed, `${step}: the dock lists every window`).toBe(windows.length)
        for (const id of open) expect(inChat.has(id) || windows.includes(id), `${step}: ${id}`).toBe(true)
      }
      check('before the list')
      act(() => seedRoster(true))
      check('first answer')
      const S8 = tab('s8', [agentTerm('pg8')], { title: 'late' })
      act(() => tabsStore.setState({ tabs: [...MAIN, S8] }))
      check('a grace')
      act(() => void vi.advanceTimersByTime(NEW_SESSION_GRACE_MS + 100))
      check('the end of a grace')
      act(() =>
        useSessionRosterStore.setState({ byKey: { [rosterKey(room.scope, 'p-website')]: { loaded: false, error: 'offline', rows: [], ended: [], sidecars: null } } }),
      )
      check('an error')
    } finally {
      vi.useRealTimers()
    }
  })

  it('guard: the Chat window wholly covered: its Sessions layer is not drawn (its tray would float over the window in front)', () => {
    const { c } = renderDesktop()
    const layer = (): string | null | undefined => frame(c, 'chat')!.querySelector('[data-sessions-dock-stub]')?.getAttribute('data-chat-active')
    expect(layer()).toBe('true')
    act(() => showWindow(ctx, 'f1'))
    act(() => toggleFill(ctx, 'f1'))
    // The Sessions layer is told the Chat window can't be seen (it then
    // draws nothing: SessionsDock's own rule).
    expect(layer()).toBe('false')
  })

  it('guard: a session waiting on the person lights the Chat app in the dock while the Chat window is minimised, not while it is in front', () => {
    const waiting: ActivityRow = {
      sessionId: 's-pg2', agentName: 'tab-pg2', projectId: 'p-website', workspacePath: '/work/website', harness: 'claude',
      display: 'waiting', lead: { state: 'waiting', outcome: 'none', since: 1, promptId: null },
      children: { subagents: 0, shells: 0, monitors: 0, crons: 0, unknown: 0, owed: 0, waiting: 1 },
      turnStartedAt: 1, evidenceAt: 1, evidenceSource: 'hook', reason: '', staleSince: null, confirmed: true, rev: 1,
    }
    const { c } = renderDesktop()
    const chatApp = (): HTMLElement => c.querySelector<HTMLElement>('[data-dock-app="chat"]')!
    act(() => activityStore.setState({ rows: new Map([[waiting.sessionId, waiting]]) } as Partial<ScopeActivity>))
    // In front: no mark.
    expect(useDesktopStackingStore.getState().get(KEY).focused).toBe('chat')
    expect(chatApp().hasAttribute('data-dock-needs')).toBe(false)
    // Minimised: the Chat app lights, and says so.
    act(() => minimiseWindow(ctx, 'chat'))
    expect(chatApp().hasAttribute('data-dock-needs')).toBe(true)
    expect(chatApp().getAttribute('aria-label')).toMatch(/needs you/)
    // The tiles' triangle beside the button, in its wrap as the badge (so
    // Terminal's cut corner never bites it), no ring (desktop-bar.css).
    expect(chatApp().querySelector('[data-dock-mark]')).toBeNull()
    expect(chatApp().closest('[data-dock-app-wrap]')!.querySelector(':scope > [data-dock-mark] [data-tile-mark="needs-you"]')).not.toBeNull()
    // Back in front: off again.
    act(() => showWindow(ctx, 'chat'))
    expect(chatApp().hasAttribute('data-dock-needs')).toBe(false)
    expect(chatApp().closest('[data-dock-app-wrap]')!.querySelector('[data-dock-mark]')).toBeNull()
  })
})

// ── One switch, or none ─────────────────────────────────────────────────

describe('Desktop mode with only one switch on is as it was', () => {
  it('guard: Desktop mode alone: every tab is a window as before, nothing in the Chat window, no dock mark', () => {
    setSwitches(true, false)
    const { c } = renderDesktop()
    expect(chatBody(c)).toBeNull()
    expect(frame(c, 'chat')!.querySelector('[data-sessions-dock-stub]')).toBeNull()
    for (const id of EVERY_TAB) expect(frame(c, id), id).not.toBeNull()
    expect(bodyIn(frame(c, 's1'), 's1')).not.toBeNull()
    expect(dockWindowCount(c, 'chat')).toBe(1)
    expect(dockWindowCount(c, 'terminal')).toBe(5)
    // The active tab effect places a session's window as it always did.
    act(() => tabsStore.getState().setActiveTab('s2'))
    expect(tabsStore.getState().activeTabId).toBe('s2')
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows.s2).toBeDefined()
    act(() => minimiseWindow(ctx, 'chat'))
    expect(c.querySelector('[data-dock-needs]')).toBeNull()
  })

  it('guard: Sessions in the Thread alone (no Desktop mode): the strip and the Chat tab swap are the tab view\'s own', () => {
    setSwitches(false, true)
    let strip: readonly Tab[] = []
    let body: { bodyTabId: string | null; swappedTabId: string | null } = { bodyTabId: null, swappedTabId: null }
    function Probe(): null {
      strip = useSessionsStrip(MAIN, 0, '/work/website')
      body = useSessionsBody(room as never, 0, '/work/website', MAIN, 'chat')
      return null
    }
    render(<Probe />)
    expect(strip.map((t) => t.id)).toEqual(['chat', 's4', 't1', 'f1'])
    view('tab-pg3')
    expect({ bodyTabId: body.bodyTabId, swappedTabId: body.swappedTabId }).toEqual({ bodyTabId: 's3', swappedTabId: 's3' })
  })
})

// ── All four combinations ───────────────────────────────────────────────

describe('no open tab is unreachable with either switch on or off', () => {
  /** What the person can reach: a window (or a dock entry that brings one
   *  up) on the desktop, a body the Chat window swaps in, or a strip tab and
   *  the Chat tab's swap in the tab view. */
  function reachable(desktop: boolean, sessions: boolean): Set<string> {
    setSwitches(desktop, sessions)
    const out = new Set<string>()
    if (desktop) {
      const { c } = renderDesktop()
      for (const id of frameIds(c)) out.add(id)
      for (const el of Array.from(chatBody(c)?.querySelectorAll<HTMLElement>('[data-tab-id]') ?? [])) out.add(el.getAttribute('data-tab-id')!)
      // The dock's apps account for every window they list.
      const listed = ['chat', 'terminal', 'file', 'browser'].reduce((n, k) => n + dockWindowCount(c, k), 0)
      expect(listed).toBe(frameIds(c).length)
      cleanup()
      return out
    }
    let strip: readonly Tab[] = []
    let body: { bodyTabId: string | null } = { bodyTabId: null }
    function Probe(): null {
      strip = useSessionsStrip(MAIN, 0, '/work/website')
      body = useSessionsBody(room as never, 0, '/work/website', MAIN, 'chat')
      return null
    }
    render(<Probe />)
    for (const t of [...strip, B1]) out.add(t.id)
    // A tab the strip leaves out is reached through the Chat tab's swap.
    const hidden = hiddenSessionsOf(ROWS)
    for (const t of MAIN) {
      if (strip.includes(t)) continue
      const agent = sessionOfHiddenTab(t, hidden)?.agentName ?? null
      view(agent)
      if (body.bodyTabId === t.id) out.add(t.id)
    }
    view(null)
    cleanup()
    return out
  }

  for (const desktop of [false, true]) {
    for (const sessions of [false, true]) {
      it(`guard: Desktop mode ${desktop ? 'on' : 'off'}, Sessions in the Thread ${sessions ? 'on' : 'off'}`, () => {
        expect([...reachable(desktop, sessions)].sort()).toEqual([...EVERY_TAB].sort())
      })
    }
  }
})
