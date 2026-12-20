// Open from the held-docs list: the person's own file-open door
// (`openFileAsTab`), so the tab joins the workspace's shared layout and only
// this window's selection moves.
import { beforeEach, describe, expect, it, vi } from 'vitest'

const mem = new Map<string, string>()
vi.stubGlobal('localStorage', {
  getItem: (k: string) => (mem.has(k) ? mem.get(k)! : null),
  setItem: (k: string, v: string) => void mem.set(k, v),
  removeItem: (k: string) => void mem.delete(k),
  clear: () => mem.clear(),
})
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => (cmd === 'daemon_ws_url' ? { state: 'unavailable', reason: 'test env', port: null, token: null } : null)),
}))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
const posts = vi.hoisted(() => [] as Array<{ route: string; body: unknown }>)
vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    daemonCliGet: primaryOnly(vi.fn(async () => ({ layoutJson: null, revision: 0 }))),
    daemonCliGetText: vi.fn(async () => ''),
    daemonCliPost: primaryOnly(vi.fn(async (route: string, body: unknown) => (posts.push({ route, body }), { success: true, revision: 1 }))),
    RecoveringError: class RecoveringError extends Error {},
  }
})
vi.mock('@/lib/daemon-reconnect', () => ({ onDaemonConnected: vi.fn() }))
vi.mock('@/lib/daemon-settings', () => ({
  settingsGet: vi.fn(async () => ({ settings: {} })),
  settingsUpdate: vi.fn(async () => ({ settings: {} })),
  settingsReset: vi.fn(async () => ({ settings: {} })),
}))
vi.mock('@/lib/workspace-agent', () => ({ agentDisplayName: vi.fn(async () => 'agent'), setChatSession: vi.fn(async () => undefined) }))
vi.mock('@/kessel/daemon-ws', () => ({
  getDaemonWs: vi.fn(async () => ({ port: 9999, token: 'tok', host: '127.0.0.1' })),
  daemonHttpBase: vi.fn(() => 'http://127.0.0.1:9999'),
  daemonWsBase: vi.fn(() => 'ws://127.0.0.1:9999'),
}))
vi.mock('@/stores/session-events', () => ({
  subscribeToWorkspaceSessionEvents: vi.fn(() => () => undefined),
  subscribeToWorkspaceTabEvents: vi.fn(() => () => undefined),
  onSessionAddedApp: vi.fn(() => () => undefined),
  onSessionRemovedApp: vi.fn(() => () => undefined),
  onAppHello: vi.fn(() => () => undefined),
}))

import { useTabsStore, type FileViewerItemData, type Tab } from '@/stores/tabs'
import { openHeldDoc } from './open-held-doc'

function fileTab(id: string, filePath: string): Tab {
  const pgId = `pg-${id}`
  return {
    id,
    title: filePath.split('/').pop()!,
    mosaicTree: pgId,
    paneGroups: new Map([[pgId, { id: pgId, items: [{ id: `it-${id}`, type: 'file-viewer', data: { filePath }, pinned: false }], activeItemIndex: 0 }]]),
  } as Tab
}
const filesOf = (tabs: Tab[]): string[] =>
  tabs.flatMap((t) => Array.from(t.paneGroups.values()).flatMap((pg) => pg.items.filter((i) => i.type === 'file-viewer').map((i) => (i.data as FileViewerItemData).filePath)))

beforeEach(() => {
  mem.clear()
  posts.length = 0
  useTabsStore.room.__test.resetLayoutSync()
  useTabsStore.setState({
    tabs: [fileTab('notes', '/k2/notes.md'), fileTab('b', '/k2/b.ts')],
    activeTabId: 'notes',
    extraGroups: [{ tabs: [fileTab('plan', '/k2/plan.md')], activeTabId: 'plan' }],
    splitCount: 2,
    activeGroupIndex: 0,
    activeWorkspaceKey: 'p-k2:w-k2',
    activeProjectId: 'p-k2',
    activeWorkspaceId: 'w-k2',
    workspaceLayouts: {},
    backgroundWorkspaces: {},
  })
})

describe('Open from the held-docs list', () => {
  it('guard: goes through the same open a person\'s file open uses, selected', () => {
    const openFileAsTab = vi.fn(() => 'opened' as const)
    openHeldDoc({ tabs: { getState: () => ({ openFileAsTab }) } as never }, '/k2', 'notes/setup.md')
    expect(openFileAsTab).toHaveBeenCalledTimes(1)
    // No `{ activate: false }`: the person asked for it, so it is selected.
    expect(openFileAsTab.mock.calls[0]).toEqual(['/k2/notes/setup.md'])
  })

  it('guard: adds the doc to the shared layout and selects it in this window only', () => {
    openHeldDoc({ tabs: useTabsStore }, '/k2', 'README.md')
    const st = useTabsStore.getState()
    // The tab is in the focused column, selected there.
    expect(filesOf(st.tabs)).toEqual(['/k2/notes.md', '/k2/b.ts', '/k2/README.md'])
    expect(st.activeTabId).toBe(st.tabs[2].id)
    expect(st.activeGroupIndex).toBe(0)
    // What every window shares has the tab, and no selection or focus.
    const shared = st.serializeCurrentLayout()
    expect(JSON.stringify(shared)).toContain('/k2/README.md')
    expect(JSON.stringify(shared)).not.toMatch(/activeTabId|activeGroupIndex/)
    // Nothing is sent to select it anywhere else.
    expect(posts.filter((p) => !p.route.startsWith('workspace-layouts/'))).toEqual([])
  })

  it('guard: a doc that already has a tab is just shown, in its own column', () => {
    openHeldDoc({ tabs: useTabsStore }, '/k2', 'plan.md')
    const st = useTabsStore.getState()
    expect(filesOf(st.tabs)).toEqual(['/k2/notes.md', '/k2/b.ts'])
    expect(st.extraGroups[0].tabs).toHaveLength(1)
    expect(st.activeGroupIndex).toBe(1)
    expect(st.extraGroups[0].activeTabId).toBe('plan')
  })
})
