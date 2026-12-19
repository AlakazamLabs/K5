// @vitest-environment jsdom
// agent-switch-hotkey-speed-2026-12-05 (switching agents by hotkey or by
// clicking had a noticeable delay). Both entry points meet in
// `setActiveWorkspace` → `_doSetActiveWorkspace`. These tests pin the shared
// path's speed contract:
//   - the active agent changes synchronously, before ANY daemon call
//     resolves (the hotkey and the click alike);
//   - a switch never re-fetches the project list;
//   - F1: a switch no longer POSTs settings/update each time; the lastActive
//     ids are written once after the hops settle (and never to a host the
//     window has since left).

import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'

// ── Every daemon call hangs: nothing the switch awaits may gate it. ──────
const never = <T,>(): Promise<T> => new Promise<T>(() => {})
const daemonCliGet = vi.fn((..._args: unknown[]) => never<unknown>())
const daemonCliPost = vi.fn((..._args: unknown[]) => never<unknown>())
vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    daemonCliGet: primaryOnly((...args: unknown[]) => daemonCliGet(...args)),
    daemonCliGetText: vi.fn(),
    daemonCliPost: primaryOnly((...args: unknown[]) => daemonCliPost(...args)),
    daemonCliPostQuery: primaryOnly(() => never<unknown>()),
  }
})

const settingsUpdate = vi.hoisted(() => vi.fn((..._args: unknown[]) => Promise.resolve({})))
vi.mock('@/lib/daemon-settings', () => ({
  settingsGet: vi.fn(() => Promise.resolve({})),
  settingsUpdate: (...args: unknown[]) => settingsUpdate(...args),
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => never<unknown>()) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(() => Promise.resolve()),
  listen: vi.fn(() => Promise.resolve(() => undefined)),
}))
vi.mock('@/lib/daemon-reconnect', () => ({ onDaemonConnected: vi.fn() }))
vi.mock('./git-init-dialog', () => ({
  useGitInitDialogStore: { getState: () => ({ open: vi.fn() }) },
}))
vi.mock('./toast', () => ({
  useToastStore: { getState: () => ({ addToast: vi.fn() }) },
}))

// The tabs store: restoreWorkspace (the stashed live view, or the layout
// load) hangs like a slow daemon would.
const restoreWorkspace = vi.fn((..._args: unknown[]) => never<void>())
const stashWorkspace = vi.fn()
vi.mock('./tabs', () => ({
  useTabsStore: {
    getState: () => ({
      stashWorkspace: (...args: unknown[]) => stashWorkspace(...args),
      clearAllTabs: vi.fn(),
      restoreWorkspace: (...args: unknown[]) => restoreWorkspace(...args),
      // Only the boot restore in `loadedStore` uses it.
      loadLayoutForWorkspace: vi.fn(() => Promise.resolve()),
      clearBackgroundWorkspace: vi.fn(),
      dirtyTabIdsForProject: () => [],
      tabs: [],
      backgroundWorkspaces: {},
    }),
  },
  ensurePinnedAgentTabForMode: vi.fn(() => never<void>()),
  registerActiveProjectIdGetter: vi.fn(),
  registerActivateProject: vi.fn(),
  registerProjectDefaultAgentGetter: vi.fn(),
  registerProjectsPathIndex: vi.fn(),
  runLeaveGuard: vi.fn(async () => 'save'),
}))
vi.mock('./focus-groups', () => ({
  useFocusGroupsStore: {
    getState: () => ({ focusGroupsEnabled: false, activeFocusGroupId: null }),
  },
}))
vi.mock('./settings', async () => {
  const { getDefaultKeybindings } = await import('@shared/hotkeys')
  const state = {
    loaded: true,
    lastActiveProjectId: null,
    lastActiveWorkspaceId: null,
    keybindings: getDefaultKeybindings(),
  }
  return { useSettingsStore: { getState: () => state } }
})
vi.mock('@/lib/workspace-switch-focus', () => ({ applyWorkspaceSwitchFocus: vi.fn() }))
vi.mock('@/lib/zen/zen-view', async (orig) => ({
  ...(await orig<typeof import('@/lib/zen/zen-view')>()),
  zenShownNow: () => false,
  zenOnNow: () => false,
}))
vi.mock('@/components/Sidebar/ActiveBar', () => ({ getActiveBarItems: () => [] }))
vi.mock('@/lib/desktop-chrome', async (orig) => ({
  ...(await orig<typeof import('@/lib/desktop-chrome')>()),
  isMacPlatform: () => true,
}))

import { renderHook, cleanup } from '@testing-library/react'
import { useProjectsStore, type ProjectWithWorkspaces } from './projects'
import { useTerminalSettingsStore } from './terminal-settings'
import { usePageViewStore } from './page-view'
import { useWorkspaceIndexShortcuts } from '@/hooks/useWorkspaceIndexShortcuts'
import {
  LAST_ACTIVE_PERSIST_DELAY_MS,
  cancelLastActivePersist,
  flushLastActivePersist,
  lastActiveWritten,
} from '@/lib/last-active-persist'
import { useConnectHostStore } from './connect-host'

function agent(id: string): ProjectWithWorkspaces {
  return {
    id,
    name: id,
    path: `/tmp/${id}`,
    color: '#fff',
    tabOrder: 0,
    lastOpenedAt: null,
    worktreeMode: 0,
    iconUrl: null,
    focusGroupId: null,
    pinned: 0,
    manuallyActive: 0,
    lastInteractionAt: null,
    createdAt: 1,
    agentEnabled: 1,
    heartbeatEnabled: 0,
    agentMode: 'custom',
    stateId: null,
    heartbeatMode: 'off',
    heartbeatSchedule: null,
    heartbeatLastFire: null,
    workspaces: [
      {
        id: `${id}-w`,
        projectId: id,
        sectionId: null,
        type: 'main',
        branch: null,
        name: 'main',
        tabOrder: 0,
        worktreePath: null,
        navVisible: 1,
        createdAt: 1,
      },
    ],
  } as unknown as ProjectWithWorkspaces
}

/** Let the store's module-load restore land so the persist gate is open
 *  (`hasLoadedFromDaemon` flips after a successful projects fetch). */
async function loadedStore(): Promise<void> {
  daemonCliGet.mockImplementationOnce(() => Promise.resolve([agent('a'), agent('b'), agent('c')]))
  await useProjectsStore.getState().fetchProjects()
  useProjectsStore.setState({ activeProjectId: 'a', activeWorkspaceId: 'a-w' })
}

function projectListFetches(): number {
  return daemonCliGet.mock.calls.filter((c) => c[1] === 'projects/list').length
}

beforeEach(async () => {
  cancelLastActivePersist()
  await loadedStore()
  daemonCliGet.mockClear()
  daemonCliPost.mockClear()
  settingsUpdate.mockClear()
  restoreWorkspace.mockClear()
  stashWorkspace.mockClear()
  useTerminalSettingsStore.setState({ shortcutLayout: 'cmd-pinned-cmdshift-active' } as never)
  usePageViewStore.setState({ page: 'agents' } as never)
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

describe('agent switch: the view changes before any daemon answer', () => {
  it('a click (setActiveWorkspace) changes the active agent synchronously', () => {
    useProjectsStore.getState().setActiveWorkspace('b', 'b-w')
    // Every daemon call and the tabs restore are still pending here.
    expect(useProjectsStore.getState().activeProjectId).toBe('b')
    expect(useProjectsStore.getState().activeWorkspaceId).toBe('b-w')
    expect(stashWorkspace).toHaveBeenCalledWith('a:a-w')
    expect(restoreWorkspace).toHaveBeenCalledWith('b:b-w', '/tmp/b')
  })

  it('the hotkey (⌘2) changes the active agent inside the keydown, before any daemon answer', () => {
    renderHook(() => useWorkspaceIndexShortcuts())
    window.dispatchEvent(new KeyboardEvent('keydown', { key: '2', code: 'Digit2', metaKey: true }))
    expect(useProjectsStore.getState().activeProjectId).toBe('b')
    expect(useProjectsStore.getState().activeWorkspaceId).toBe('b-w')
  })

  it('a switch never re-fetches the project list', () => {
    useProjectsStore.getState().setActiveWorkspace('b', 'b-w')
    useProjectsStore.getState().setActiveWorkspace('c', 'c-w')
    useProjectsStore.getState().setActiveProject('a')
    expect(projectListFetches()).toBe(0)
  })
})

describe('F1: lastActive is written once after the hops settle', () => {
  it('no settings/update per switch; one write with the last target', () => {
    vi.useFakeTimers()
    useProjectsStore.getState().setActiveWorkspace('b', 'b-w')
    useProjectsStore.getState().setActiveWorkspace('c', 'c-w')
    expect(settingsUpdate).not.toHaveBeenCalled()
    vi.advanceTimersByTime(LAST_ACTIVE_PERSIST_DELAY_MS - 1)
    expect(settingsUpdate).not.toHaveBeenCalled()
    vi.advanceTimersByTime(1)
    expect(settingsUpdate).toHaveBeenCalledTimes(1)
    expect(settingsUpdate).toHaveBeenCalledWith({ lastActiveProjectId: 'c', lastActiveWorkspaceId: 'c-w' }, { keepalive: false, onlyIf: expect.any(Function) })
  })

  it('the project-rail click path (setActiveProject) is coalesced the same way', () => {
    vi.useFakeTimers()
    useProjectsStore.getState().setActiveProject('b')
    expect(useProjectsStore.getState().activeProjectId).toBe('b')
    expect(settingsUpdate).not.toHaveBeenCalled()
    vi.advanceTimersByTime(LAST_ACTIVE_PERSIST_DELAY_MS)
    expect(settingsUpdate).toHaveBeenCalledTimes(1)
    expect(settingsUpdate.mock.calls[0][0]).toEqual({ lastActiveProjectId: 'b', lastActiveWorkspaceId: 'b-w' })
  })

  it('hopping back to the ids already written writes nothing', async () => {
    vi.useFakeTimers()
    useProjectsStore.getState().setActiveWorkspace('b', 'b-w')
    vi.advanceTimersByTime(LAST_ACTIVE_PERSIST_DELAY_MS)
    expect(settingsUpdate).toHaveBeenCalledTimes(1)
    await Promise.resolve()
    useProjectsStore.getState().setActiveWorkspace('c', 'c-w')
    useProjectsStore.getState().setActiveWorkspace('b', 'b-w')
    vi.advanceTimersByTime(LAST_ACTIVE_PERSIST_DELAY_MS)
    expect(settingsUpdate).toHaveBeenCalledTimes(1)
  })

  it('a failed write is retried by the next switch to those ids', async () => {
    vi.useFakeTimers()
    settingsUpdate.mockImplementationOnce(() => Promise.reject(new Error('down')))
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {})
    useProjectsStore.getState().setActiveWorkspace('b', 'b-w')
    vi.advanceTimersByTime(LAST_ACTIVE_PERSIST_DELAY_MS)
    await vi.waitFor(() => expect(warn).toHaveBeenCalledWith('[projects] lastActive persist failed:', expect.any(Error)))
    warn.mockRestore()
    useProjectsStore.getState().setActiveWorkspace('c', 'c-w')
    useProjectsStore.getState().setActiveWorkspace('b', 'b-w')
    vi.advanceTimersByTime(LAST_ACTIVE_PERSIST_DELAY_MS)
    expect(settingsUpdate).toHaveBeenCalledTimes(2)
    expect(settingsUpdate.mock.calls[1][0]).toEqual({ lastActiveProjectId: 'b', lastActiveWorkspaceId: 'b-w' })
  })

  it('window close flushes a waiting write at once', () => {
    vi.useFakeTimers()
    useProjectsStore.getState().setActiveWorkspace('c', 'c-w')
    void flushLastActivePersist()
    expect(settingsUpdate).toHaveBeenCalledTimes(1)
    // In a request that outlives the page.
    expect(settingsUpdate).toHaveBeenCalledWith({ lastActiveProjectId: 'c', lastActiveWorkspaceId: 'c-w' }, { keepalive: true, onlyIf: expect.any(Function) })
    vi.advanceTimersByTime(LAST_ACTIVE_PERSIST_DELAY_MS)
    expect(settingsUpdate).toHaveBeenCalledTimes(1)
  })

  it('a close can wait for it: the flush is done when the write is, also one already on its way', async () => {
    let answer: (v: object) => void = () => {}
    settingsUpdate.mockImplementationOnce(() => new Promise((r) => { answer = r }))
    vi.useFakeTimers()
    useProjectsStore.getState().setActiveWorkspace('c', 'c-w')
    vi.advanceTimersByTime(LAST_ACTIVE_PERSIST_DELAY_MS)
    let done = false
    const flushed = flushLastActivePersist().then(() => { done = true })
    await Promise.resolve()
    expect(settingsUpdate).toHaveBeenCalledTimes(1)
    expect(done).toBe(false)
    answer({})
    await flushed
    expect(done).toBe(true)
  })

  it('a write tried again after the window has left the server gives up', () => {
    vi.useFakeTimers()
    useProjectsStore.getState().setActiveWorkspace('c', 'c-w')
    vi.advanceTimersByTime(LAST_ACTIVE_PERSIST_DELAY_MS)
    const { onlyIf } = settingsUpdate.mock.calls[0][1] as { onlyIf: () => boolean }
    expect(onlyIf()).toBe(true)
    const before = useConnectHostStore.getState().activeHost
    useConnectHostStore.setState({ activeHost: { id: 'remote-1', label: 'remote', hostname: 'remote.example', port: 443, token: 'tok' } as never })
    expect(onlyIf()).toBe(false)
    useConnectHostStore.setState({ activeHost: before } as never)
  })

  it('both ways a window closes wait for it, and the page going away sends it', () => {
    const app = readFileSync(resolve(__dirname, '../App.tsx'), 'utf8')
    const save = app.slice(app.indexOf('const saveAllWorkspaces'), app.indexOf('// Force quit'))
    expect(save).toContain('await lastActiveWritten()')
    const board = app.slice(app.indexOf("listen('board-file:quit-requested'"), app.indexOf("invoke('board_file_quit_now')"))
    expect(board).toContain('await lastActiveWritten()')
    for (const close of [app.slice(app.indexOf('const forceQuit')), app.slice(app.indexOf("listen('tauri://close-requested'"))]) {
      const [saves, destroys] = [close.indexOf('await saveAllWorkspaces()'), close.indexOf('.destroy()')]
      expect(saves).toBeGreaterThan(0)
      expect(saves).toBeLessThan(destroys)
    }
    expect(app).toContain("addEventListener('pagehide'")
  })

  it('a quit does not wait for a write to the server that was left', async () => {
    settingsUpdate.mockImplementationOnce(() => new Promise(() => {}))
    vi.useFakeTimers()
    useProjectsStore.getState().setActiveWorkspace('c', 'c-w')
    vi.advanceTimersByTime(LAST_ACTIVE_PERSIST_DELAY_MS)
    cancelLastActivePersist()
    let done = false
    void lastActiveWritten().then(() => { done = true })
    await vi.advanceTimersByTimeAsync(0)
    expect(done).toBe(true)
  })

  it('a host switch drops the waiting write (it would land on the new host)', () => {
    vi.useFakeTimers()
    useProjectsStore.getState().setActiveWorkspace('c', 'c-w')
    const before = useConnectHostStore.getState().activeHost
    useConnectHostStore.setState({
      activeHost: { id: 'remote-1', label: 'remote', hostname: 'remote.example', port: 443, token: 'tok' } as never,
    })
    vi.advanceTimersByTime(LAST_ACTIVE_PERSIST_DELAY_MS)
    expect(settingsUpdate).not.toHaveBeenCalled()
    useConnectHostStore.setState({ activeHost: before } as never)
  })
})
