// @vitest-environment jsdom
//
// The +'s earlier list behind "New + menu" (old-plus-list.tsx): the tests it
// had when it was the only menu, with the switch off; then the switch itself
// and the dock's +. Goes when the list goes.
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { useConnectHostStore } from '@/stores/connect-host'
import { LOCAL_HOME_HOST } from '@/lib/host-key'
import { __resetServerScopesForTests, noteServerVersion, scopeForHost } from '@/kessel/server-scope'
import * as daemonCli from '@/lib/daemon-cli'

// The chord labels below are the macOS glyphs (shortcut-label.ts paints
// Super+… on Linux and none on Windows). Pin a Mac navigator before any
// module computes a label.
const setPlatform = vi.hoisted(() => {
  const set = (platform: string): void => {
    Object.defineProperty(window.navigator, 'platform', { value: platform, configurable: true })
  }
  set('MacIntel')
  return set
})
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { invoke } from '@tauri-apps/api/core'
import ContextMenu from '@/components/ContextMenu/ContextMenu'
import { TabBar } from '@/components/TabBar/TabBar'
import { daemonCliPost } from '@/lib/daemon-cli'
import { useContextMenuStore } from '@/stores/context-menu'
import { usePresetsStore, type AgentPreset } from '@/stores/presets'
import { useProjectsStore } from '@/stores/projects'
import { useSettingsStore } from '@/stores/settings'
import { FEATURE_ICONS } from '@/components/icons/feature-icons'
import {
  adoptApiSandboxSession,
  registerProjectsPathIndex,
  useTabsStore,
  type BrowserItemData,
  type TerminalItemData,
} from '@/stores/tabs'
import { useToastStore } from '@/stores/toast'
import { primaryRoom } from '@/stores/room'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { applyAppZoomToDocument } from '@/lib/app-zoom'
import { setLocalFlag } from '@/lib/editor/local-flag'
import { tourWorkspace } from '@/lib/tours/tour-workspace'
import { NEW_PLUS_MENU_KEY, openOldPlusList } from './old-plus-list'

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async () => null),
}))

vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async () => () => {}),
}))

const presses = vi.hoisted(() => ({ taken: 0 }))
vi.mock('@/lib/press', async (orig) => {
  const real = await orig<typeof import('@/lib/press')>()
  return { ...real, takePress: (...a: Parameters<typeof real.takePress>) => (presses.taken++, real.takePress(...a)) }
})

vi.mock('@/lib/daemon-cli', async () => {
  const actual = await vi.importActual<typeof import('@/lib/daemon-cli')>('@/lib/daemon-cli')
  return {
    ...actual,
    daemonCliPost: vi.fn(async (_scope: unknown, route: string) => {
      if (route === 'agents/ensure-cli') return { ok: true, installed: false }
      if (route === 'fs/untitled-name') return { name: 'Untitled' }
      return {}
    }),
  }
})

if (typeof Element !== 'undefined' && typeof Element.prototype.scrollIntoView !== 'function') {
  Element.prototype.scrollIntoView = () => {}
}

const realAddTab = useTabsStore.getState().addTab
const realAddTabToGroup = useTabsStore.getState().addTabToGroup
const realLaunch = usePresetsStore.getState().launchPreset
const realFetch = usePresetsStore.getState().fetchPresets

function preset(over: Partial<AgentPreset> & Pick<AgentPreset, 'id' | 'label'>): AgentPreset {
  return {
    command: over.label.toLowerCase(),
    icon: null,
    enabled: 1,
    sortOrder: 0,
    isBuiltIn: 1,
    createdAt: 1,
    ...over,
  }
}

function resetTabs(): void {
  useTabsStore.setState({
    tabs: [],
    activeTabId: null,
    splitCount: 1,
    extraGroups: [],
    activeGroupIndex: 0,
    activeWorkspaceKey: null,
    addTab: realAddTab,
    addTabToGroup: realAddTabToGroup,
  })
}

function seedTabs(groupIndex: number, count: number): void {
  if (groupIndex > 0) {
    const extra = useTabsStore.getState().extraGroups.slice()
    while (extra.length < groupIndex) extra.push({ tabs: [], activeTabId: null })
    useTabsStore.setState({
      splitCount: Math.max(useTabsStore.getState().splitCount, groupIndex + 1),
      extraGroups: extra,
    })
  }
  for (let i = 0; i < count; i++) {
    useTabsStore.getState().addTabToGroup(groupIndex, '/ws', { title: `T${groupIndex}-${i}` })
  }
}

function watchAdds(): ReturnType<typeof vi.fn> {
  const orig = useTabsStore.getState().addTabToGroup
  const spy = vi.fn(orig)
  useTabsStore.setState({ addTabToGroup: spy })
  return spy
}

function renderBar(groupIndex = 0) {
  return renderInPrimaryRoom(
    <>
      <TabBar cwd="/ws" groupIndex={groupIndex} />
      <ContextMenu />
    </>,
  )
}

/** A server that says it can run a sandbox (0.46.17): only there does
 *  Option offer "open in sandbox". */
function sandboxServer(): void {
  noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1', 'sandbox-microvm-v1'])
}

async function openPlus(): Promise<HTMLButtonElement> {
  const add = document.querySelector('[data-tab-add]') as HTMLButtonElement | null
  expect(add).toBeTruthy()
  await act(async () => {
    fireEvent.click(add!)
  })
  return add!
}

describe('guard: with "New + menu" off, the tab bar’s + opens the list as it was', () => {
  beforeEach(() => {
    // A server with a device lane, and with `board_file_preview` off (the Board row is its own test).
    noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1'])
    localStorage.clear()
    setLocalFlag(NEW_PLUS_MENU_KEY, false, true)
    resetTabs()
    usePresetsStore.setState({
      presets: [],
      showPresetsBar: true,
      launchPreset: realLaunch,
      fetchPresets: vi.fn(async () => {}),
    })
    useContextMenuStore.getState().close()
    vi.mocked(invoke).mockClear()
  })

  afterEach(() => {
    __resetServerScopesForTests()
    cleanup()
    useContextMenuStore.getState().close()
    resetTabs()
    registerProjectsPathIndex(() => [])
    useProjectsStore.setState({
      projects: [],
      activeProjectId: null,
      activeWorkspaceId: null,
    })
    useToastStore.setState({ toasts: [] })
    usePresetsStore.setState({
      presets: [],
      showPresetsBar: true,
      launchPreset: realLaunch,
      fetchPresets: realFetch,
    })
    localStorage.clear()
  })

  function llmPresets(): void {
    useSettingsStore.setState({ defaultAgent: 'claude' })
    usePresetsStore.setState({
      presets: [
        preset({ id: 'claude', label: 'Claude', command: 'claude', icon: 'C' }),
        preset({ id: 'codex', label: 'Codex', command: 'codex', icon: 'X' }),
        preset({ id: 'off', label: 'Off', command: 'grok', enabled: 0 }),
      ],
    })
  }

  async function openHeld(altKey: boolean): Promise<void> {
    const add = document.querySelector('[data-tab-add]') as HTMLButtonElement
    await act(async () => {
      fireEvent.click(add, { altKey })
    })
  }

  it('clicking + does not add a tab until Terminal is chosen, including column 1', async () => {
    seedTabs(1, 1)
    useTabsStore.setState({ activeGroupIndex: 0 })
    const beforeRoot = useTabsStore.getState().tabs.length
    const beforeExtra = useTabsStore.getState().extraGroups[0].tabs.length
    const addSpy = watchAdds()
    renderBar(1)

    await openPlus()
    expect(addSpy).not.toHaveBeenCalled()
    expect(useTabsStore.getState().tabs).toHaveLength(beforeRoot)
    expect(useTabsStore.getState().extraGroups[0].tabs).toHaveLength(beforeExtra)
    expect(useContextMenuStore.getState().isOpen).toBe(true)

    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Terminal/ }))
    })
    expect(addSpy).toHaveBeenCalledTimes(1)
    expect(addSpy).toHaveBeenCalledWith(1, '/ws')
    expect(useTabsStore.getState().tabs).toHaveLength(beforeRoot)
    expect(useTabsStore.getState().extraGroups[0].tabs).toHaveLength(beforeExtra + 1)
    expect(useTabsStore.getState().activeGroupIndex).toBe(0)
  })

  it('Esc and a click outside create nothing', async () => {
    seedTabs(0, 1)
    const addSpy = watchAdds()
    renderBar(0)

    await openPlus()
    await act(async () => {
      fireEvent.keyDown(window, { key: 'Escape' })
    })
    expect(addSpy).not.toHaveBeenCalled()
    expect(useContextMenuStore.getState().isOpen).toBe(false)

    await openPlus()
    const backdrop = document.querySelector('[data-context-backdrop]')
    expect(backdrop).toBeTruthy()
    await act(async () => {
      fireEvent.mouseDown(backdrop!)
    })
    expect(addSpy).not.toHaveBeenCalled()
    expect(useContextMenuStore.getState().isOpen).toBe(false)
    expect(useTabsStore.getState().tabs).toHaveLength(1)
  })

  it('New File and Browser from column 1 append there and an empty url does not call browser_create', async () => {
    seedTabs(1, 1)
    useTabsStore.setState({ activeGroupIndex: 0 })
    renderBar(1)

    await openPlus()
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /^New File/ }))
    })
    await waitFor(() =>
      expect(useTabsStore.getState().extraGroups[0].tabs.map((t) => t.title)).toContain('Untitled'),
    )
    expect(useTabsStore.getState().tabs.map((t) => t.title)).not.toContain('Untitled')

    vi.mocked(invoke).mockClear()
    await openPlus()
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Browser' }))
    })
    expect(vi.mocked(invoke).mock.calls.map((c) => c[0])).not.toContain('browser_create')
    expect(useTabsStore.getState().tabs.map((t) => t.title)).not.toContain('Browser')
    const browser = useTabsStore.getState().extraGroups[0].tabs.find((t) => t.title === 'Browser')
    expect(browser).toBeTruthy()
    const item = Array.from(browser!.paneGroups.values())[0].items[0]
    expect(item.type).toBe('browser')
    expect((item.data as BrowserItemData).url).toBe('')
  })

  it('with the launch bar hidden and the agent list never loaded, + loads it and lists the agents', async () => {
    const fetchPresets = vi.fn(async () => {
      usePresetsStore.setState({
        presets: [preset({ id: 'claude', label: 'Claude', icon: null, command: 'claude', enabled: 1 })],
        presetsLoaded: true,
      })
    })
    usePresetsStore.setState({ presets: [], presetsLoaded: false, showPresetsBar: false, fetchPresets })
    seedTabs(1, 1)
    useTabsStore.setState({ activeGroupIndex: 0 })
    renderBar(1)
    await openPlus()

    expect(fetchPresets).toHaveBeenCalledTimes(1)
    const items = useContextMenuStore.getState().items
    expect(items.filter((item) => item.id.startsWith('preset:')).map((item) => item.label)).toEqual(['Claude'])
  })

  it('a preset row launches into this bar group in strip order, and disabled rows are absent', async () => {
    usePresetsStore.setState({
      presets: [
        preset({ id: 'zed', label: 'Zed', icon: '⚡', command: 'zed', enabled: 1 }),
        preset({ id: 'off', label: 'Off', command: 'off', enabled: 0 }),
        preset({ id: 'claude', label: 'Claude', icon: null, command: 'claude', enabled: 1 }),
      ],
    })
    seedTabs(1, 1)
    useTabsStore.setState({ activeGroupIndex: 0 })
    renderBar(1)
    await openPlus()

    const items = useContextMenuStore.getState().items
    expect(items.map((item) => item.label)).toEqual([
      'Terminal',
      'New File',
      'Browser',
      'Design',
      'Mobile',
      'Changes',
      '',
      'Zed',
      'Claude',
    ])
    expect(items.find((item) => item.label === 'Zed')?.type).toBeUndefined()
    expect(items.some((item) => item.type === 'separator')).toBe(true)
    expect(items.map((item) => item.label)).not.toContain('Off')
    expect(screen.getByText('⚡')).toBeTruthy()
    const claude = screen.getByRole('button', { name: /^Claude/ })
    expect(claude.querySelector('svg')).toBeTruthy()

    const enabled = usePresetsStore.getState().presets.filter((p) => p.enabled)
    expect(items.filter((item) => item.id.startsWith('preset:')).map((item) => item.label)).toEqual(
      enabled.map((p) => p.label),
    )

    await act(async () => {
      fireEvent.click(claude)
    })
    expect(useTabsStore.getState().tabs.map((t) => t.title)).not.toContain('Claude')
    expect(useTabsStore.getState().extraGroups[0].tabs.map((t) => t.title)).toContain('Claude')
    expect(useTabsStore.getState().activeGroupIndex).toBe(0)
  })

  it('the Board row: only on a server with the feature; it creates in the bar’s folder and opens what comes back', async () => {
    const post = vi.spyOn(daemonCli, 'daemonCliPost').mockResolvedValue({ path: '/tmp/k2-plus-menu/Untitled-2.k5board', name: 'Untitled-2.k5board', hash: 'sha256-x' } as never)
    usePresetsStore.setState({ presets: [] })
    seedTabs(0, 1)
    renderBar(0)
    await openPlus()
    expect(useContextMenuStore.getState().items.map((i) => i.label)).not.toContain('Board')
    await act(async () => useContextMenuStore.getState().close())

    noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1', 'board-file-v1'])
    await openPlus()
    const items = useContextMenuStore.getState().items
    expect(items.map((i) => i.label)).toEqual(['Terminal', 'New File', 'Browser', 'Design', 'Board', 'Mobile', 'Changes'])
    expect(items.find((i) => i.id === 'board')?.badge).toBe('Beta')
    // Its own icon, never Design's palette.
    const iconOf = (id: string): unknown => (items.find((i) => i.id === id)?.icon as { type?: unknown } | undefined)?.type
    expect(iconOf('board')).toBe(FEATURE_ICONS.board)
    expect(iconOf('design')).toBe(FEATURE_ICONS.design)
    expect(iconOf('board')).not.toBe(iconOf('design'))
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Board/ }))
    })
    await waitFor(() => expect(post.mock.calls.some((c) => c[1] === 'board/file/create')).toBe(true))
    // Exactly one board is asked for.
    expect(post.mock.calls.filter((c) => c[1] === 'board/file/create')).toHaveLength(1)
    const [, , body] = post.mock.calls.find((c) => c[1] === 'board/file/create')!
    expect(Object.keys(body as object)).toEqual(['dir'])
    await waitFor(() => {
      const paths = useTabsStore.getState().tabs.flatMap((t) => [...t.paneGroups.values()].flatMap((pg) => pg.items.map((it) => (it.data as { filePath?: string } | undefined)?.filePath)))
      expect(paths).toContain('/tmp/k2-plus-menu/Untitled-2.k5board')
    })
    post.mockRestore()
  })

  it('the Desktop row (Beta): only on a server with remote-desktop-v1; each click opens another Desktop tab (LD-35)', async () => {
    usePresetsStore.setState({ presets: [] })
    seedTabs(0, 1)
    renderBar(0)
    await openPlus()
    expect(useContextMenuStore.getState().items.map((i) => i.id)).not.toContain('desktop')
    await act(async () => useContextMenuStore.getState().close())

    noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1', 'remote-desktop-v1'])
    await openPlus()
    const items = useContextMenuStore.getState().items
    expect(items.map((i) => i.label)).toEqual(['Terminal', 'New File', 'Browser', 'Design', 'Mobile', 'Desktop', 'Changes'])
    expect(items.find((i) => i.id === 'desktop')?.badge).toBe('Beta')
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Desktop/ }))
    })
    const desktops = (): number =>
      useTabsStore.getState().tabs.filter((t) => [...t.paneGroups.values()].some((pg) => pg.items.some((it) => it.type === 'desktop'))).length
    expect(desktops()).toBe(1)
    await openPlus()
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Desktop/ }))
    })
    expect(desktops()).toBe(2)
  })

  it('the Board row is in the first list, not only after a repaint: a second open with the changes state cached keeps it', async () => {
    // No Board in the + menu. The first `show` left the row
    // out and only a repaint (Option, or the git probe moving the changes
    // state) added it, so once the state was cached it never came back.
    // git/info answers the same each time (a clean repo), so the second open
    // starts from the cached 'clean' and the probe moves nothing: no repaint.
    const get = vi.spyOn(daemonCli, 'daemonCliGet').mockImplementation((async (_scope: unknown, route: string) => {
      if (route === 'git/info') return { isRepo: true, gitAvailable: true, changedFiles: 0, untrackedFiles: 0 }
      return {}
    }) as never)
    usePresetsStore.setState({ presets: [] })
    seedTabs(0, 1)
    renderBar(0)
    noteServerVersion(LOCAL_HOME_HOST, null, ['board-file-v1'])
    await openPlus()
    await waitFor(() => expect(get.mock.calls.some((c) => c[1] === 'git/info')).toBe(true))
    expect(useContextMenuStore.getState().items.map((i) => i.label)).toContain('Board')
    await act(async () => useContextMenuStore.getState().close())
    get.mockClear()
    await openPlus()
    await waitFor(() => expect(get.mock.calls.some((c) => c[1] === 'git/info')).toBe(true))
    await act(async () => {})
    expect(useContextMenuStore.getState().isOpen).toBe(true)
    expect(useContextMenuStore.getState().items.map((i) => i.label)).toContain('Board')
    get.mockRestore()
  })

  it('guard: Changes starts from the answer the window already has for the folder (asked on the room’s own scope)', async () => {
    const { probeChangesMenuState } = await import('@/stores/git-changes')
    const get = vi.spyOn(daemonCli, 'daemonCliGet').mockImplementation((async (_scope: unknown, route: string) => {
      if (route === 'git/info') return { isRepo: true, gitAvailable: true, changedFiles: 2, untrackedFiles: 0 }
      return {}
    }) as never)
    // The tab bar (or the panel) asked a moment ago.
    await probeChangesMenuState(primaryRoom().scope, '/ws')
    // Now git takes its time: the list shows what is known at once.
    get.mockImplementation((async (_scope: unknown, route: string) => (route === 'git/info' ? new Promise(() => {}) : {})) as never)
    seedTabs(0, 1)
    renderBar(0)
    await openPlus()
    const changes = useContextMenuStore.getState().items.find((i) => i.id === 'changes')!
    expect(changes.enabled).not.toBe(false)
    expect(changes.tooltip).toBeUndefined()
    get.mockRestore()
  })

  it('a refused create opens no tab and names the folder and the reason', async () => {
    noteServerVersion(LOCAL_HOME_HOST, null, ['board-file-v1'])
    const post = vi.spyOn(daemonCli, 'daemonCliPost').mockRejectedValue(new Error('this folder is read only'))
    seedTabs(0, 1)
    const tabsBefore = useTabsStore.getState().tabs.length
    renderBar(0)
    await openPlus()
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Board/ }))
    })
    await waitFor(() => expect(post).toHaveBeenCalled())
    await waitFor(() => expect(useToastStore.getState().toasts.some((t) => /read only/.test(t.message) && /Couldn’t make a new board/.test(t.message))).toBe(true))
    expect(useTabsStore.getState().tabs.length).toBe(tabsBefore)
    post.mockRestore()
  })

  it('omits the separator when no preset is enabled', async () => {
    usePresetsStore.setState({
      presets: [preset({ id: 'off', label: 'Off', enabled: 0 })],
    })
    seedTabs(0, 1)
    renderBar(0)
    await openPlus()
    const items = useContextMenuStore.getState().items
    expect(items.map((item) => item.label)).toEqual(['Terminal', 'New File', 'Browser', 'Design', 'Mobile', 'Changes'])
    expect(items.some((item) => item.type === 'separator')).toBe(false)
    expect(items.find((item) => item.id === 'browser')?.icon).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Off' })).toBeNull()
  })

  it('off macOS the Terminal and New File rows show no Mac glyphs', async () => {
    setPlatform('Linux x86_64')
    try {
      seedTabs(0, 1)
      renderBar(0)
      await openPlus()
      const items = useContextMenuStore.getState().items
      expect(items.find((item) => item.id === 'terminal')?.shortcut).toBe('Super+T')
      expect(items.find((item) => item.id === 'new-file')?.shortcut).toBe('Super+N')
      expect(document.querySelector('[data-context-menu]')?.textContent).not.toMatch(/[⌘⇧]/)
    } finally {
      setPlatform('MacIntel')
    }
  })

  it('puts ⇧⌘T on the workspace default agent, not the first preset', async () => {
    usePresetsStore.setState({
      presets: [
        preset({ id: 'claude', label: 'Claude', sortOrder: 0 }),
        preset({ id: 'codex', label: 'Codex', sortOrder: 1 }),
      ],
    })
    useSettingsStore.setState({ defaultAgent: 'claude' })
    useProjectsStore.setState({
      activeProjectId: 'p',
      projects: [
        {
          id: 'p',
          path: '/ws',
          defaultAgent: 'codex',
          workspaces: [],
        } as never,
      ],
    })
    seedTabs(0, 1)
    renderBar(0)
    await openPlus()
    const items = useContextMenuStore.getState().items
    expect(items.find((item) => item.label === 'Claude')?.shortcut).toBeUndefined()
    expect(items.find((item) => item.label === 'Codex')?.shortcut).toBe('⇧⌘T')
    const shift = document.querySelector('[data-context-menu] .key-symbol')
    expect(
      Array.from(document.querySelectorAll('[data-context-menu] .key-symbol')).some(
        (node) => node.textContent === '⇧' && node.parentElement?.textContent === '⇧⌘T',
      ),
    ).toBe(true)
    expect(shift).toBeTruthy()
  })

  it('Option down adds open in sandbox and Beta on enabled presets only, and keyup restores the shortcut', async () => {
    sandboxServer()
    seedTabs(0, 1)
    llmPresets()
    renderBar(0)
    await openHeld(false)
    expect(useContextMenuStore.getState().isOpen).toBe(true)
    expect(screen.queryByText('open in sandbox')).toBeNull()

    const before = useContextMenuStore.getState().items.length
    await act(async () => {
      fireEvent.keyDown(window, { key: 'Alt' })
      fireEvent.keyDown(window, { key: 'Alt' })
    })
    expect(useContextMenuStore.getState().isOpen).toBe(true)
    expect(useContextMenuStore.getState().items).toHaveLength(before)
    expect(screen.getAllByText('open in sandbox')).toHaveLength(2)
    expect(screen.getAllByText('Beta')).toHaveLength(2)
    expect(screen.queryByRole('button', { name: 'Off' })).toBeNull()
    const held = useContextMenuStore.getState().items
    for (const id of ['terminal', 'new-file', 'browser']) {
      const row = held.find((item) => item.id === id)
      expect(row?.hint).toBeUndefined()
      expect(row?.badge).toBeUndefined()
    }
    expect(held.find((item) => item.id === 'terminal')?.shortcut).toBe('⌘T')
    expect(held.find((item) => item.id === 'new-file')?.shortcut).toBe('⌘N')
    const claude = held.find((item) => item.id === 'preset:claude')
    const codex = held.find((item) => item.id === 'preset:codex')
    expect(claude?.hint).toBe('open in sandbox')
    expect(claude?.badge).toBe('Beta')
    expect(claude?.shortcut).toBeUndefined()
    expect(codex?.hint).toBe('open in sandbox')
    expect(codex?.badge).toBe('Beta')
    expect(codex?.shortcut).toBeUndefined()

    await act(async () => {
      fireEvent.keyUp(window, { key: 'Alt' })
    })
    expect(useContextMenuStore.getState().isOpen).toBe(true)
    expect(screen.queryByText('open in sandbox')).toBeNull()
    expect(screen.queryByText('Beta')).toBeNull()
    const restored = useContextMenuStore.getState().items
    expect(restored.find((item) => item.id === 'preset:claude')?.shortcut).toBe('⇧⌘T')
    expect(restored.find((item) => item.id === 'preset:codex')?.shortcut).toBeUndefined()
    expect(restored.find((item) => item.id === 'terminal')?.shortcut).toBe('⌘T')
  })

  it('opening with Option already held starts in that picture, and blur clears only the hint', async () => {
    sandboxServer()
    seedTabs(0, 1)
    llmPresets()
    renderBar(0)
    await openHeld(true)
    expect(useContextMenuStore.getState().isOpen).toBe(true)
    expect(screen.getAllByText('open in sandbox')).toHaveLength(2)
    expect(screen.getAllByText('Beta')).toHaveLength(2)

    await act(async () => {
      window.dispatchEvent(new Event('blur'))
    })
    expect(useContextMenuStore.getState().isOpen).toBe(true)
    expect(screen.queryByText('open in sandbox')).toBeNull()
    expect(useContextMenuStore.getState().items.find((item) => item.id === 'preset:claude')?.shortcut).toBe('⇧⌘T')
  })

  it('a server that can not sandbox: Option shows no sandbox hint and an Option-click launches normally', async () => {
    // The default server here lists no sandbox-microvm-v1 (a Mac, any
    // build without the microVM backend): no "open in sandbox" promise,
    // and Option-click is the plain launch, never a sandbox/open (0.46.17).
    seedTabs(0, 1)
    llmPresets()
    const launch = vi.fn(async () => {})
    usePresetsStore.setState({ launchPreset: launch })
    vi.mocked(daemonCliPost).mockClear()
    renderBar(0)
    await openHeld(true)
    expect(screen.queryByText('open in sandbox')).toBeNull()
    expect(screen.queryByText('Beta')).toBeNull()
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Codex/ }), { altKey: true })
      await Promise.resolve()
    })
    expect(launch).toHaveBeenCalledTimes(1)
    expect(vi.mocked(daemonCliPost).mock.calls.some((call) => call[1] === 'sandbox/open')).toBe(false)
  })

  it('a preset click without Option calls launchPreset and does not post sandbox/open', async () => {
    seedTabs(0, 1)
    llmPresets()
    const launch = vi.fn(async () => {})
    usePresetsStore.setState({ launchPreset: launch })
    vi.mocked(daemonCliPost).mockClear()
    renderBar(0)
    await openHeld(false)
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Codex/ }))
    })
    expect(launch).toHaveBeenCalledTimes(1)
    expect(launch).toHaveBeenCalledWith(useTabsStore, 'codex', '/ws', 'tab', 0, expect.objectContaining({ cwd: '/ws', group: 0 }))
    expect(vi.mocked(daemonCliPost).mock.calls.some((call) => call[1] === 'sandbox/open')).toBe(false)
  })

  it('Option-click posts sandbox/open and does not call launchPreset; 409 adds no tab', async () => {
    sandboxServer()
    seedTabs(1, 1)
    llmPresets()
    const launch = vi.fn(async () => {})
    usePresetsStore.setState({ launchPreset: launch })
    vi.mocked(daemonCliPost).mockClear()
    vi.mocked(daemonCliPost).mockRejectedValueOnce(
      new Error("this computer can't run a sandboxed session. Run it without Option held, knowing it runs as you."),
    )
    useToastStore.setState({ toasts: [] })
    const beforeRoot = useTabsStore.getState().tabs.length
    const beforeExtra = useTabsStore.getState().extraGroups[0].tabs.length
    renderBar(1)
    await openHeld(true)
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Codex/ }), { altKey: true })
      await Promise.resolve()
    })
    expect(launch).not.toHaveBeenCalled()
    expect(vi.mocked(daemonCliPost)).toHaveBeenCalledWith(scopeForHost(LOCAL_HOME_HOST), 'sandbox/open', {
      project_path: '/ws',
      preset_id: 'codex',
    })
    expect(useTabsStore.getState().tabs).toHaveLength(beforeRoot)
    expect(useTabsStore.getState().extraGroups[0].tabs).toHaveLength(beforeExtra)
    expect(
      useToastStore.getState().toasts.some((toast) =>
        toast.message.includes("this computer can't run a sandboxed session."),
      ),
    ).toBe(true)
  })

  it('a 200 places the microvm tab in the clicked group even when hideApiSessions is on', async () => {
    sandboxServer()
    seedTabs(1, 1)
    llmPresets()
    registerProjectsPathIndex(() => [
      { id: 'p', path: '/ws', primaryWorkspaceId: 'w', hideApiSessions: true },
    ])
    const hidden = adoptApiSandboxSession({
      kind: 'session_added',
      workspace_path: '/ws',
      pane_group_id: null,
      agent_name: 'api-owner-broadcast',
      command: 'codex',
      args: [],
      session_id: 'sess-broadcast',
      isV2: true,
      sandbox_backend: 'microvm',
    })
    expect(hidden).toBe(false)
    const beforeRoot = useTabsStore.getState().tabs.length
    const launch = vi.fn(async () => {})
    usePresetsStore.setState({ launchPreset: launch })
    vi.mocked(daemonCliPost).mockResolvedValueOnce({
      sessionId: 'sess-clicked',
      agentName: 'api-owner-clicked',
      sandbox: 'microvm',
    })
    renderBar(1)
    await openHeld(false)
    await act(async () => {
      fireEvent.keyDown(window, { key: 'Alt' })
    })
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Claude/ }), { altKey: true })
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(launch).not.toHaveBeenCalled()
    expect(vi.mocked(daemonCliPost)).toHaveBeenCalledWith(scopeForHost(LOCAL_HOME_HOST), 'sandbox/open', {
      project_path: '/ws',
      preset_id: 'claude',
    })
    expect(useTabsStore.getState().tabs).toHaveLength(beforeRoot)
    const column = useTabsStore.getState().extraGroups[0]
    const added = column.tabs.find((tab) =>
      [...tab.paneGroups.values()].some((pg) =>
        pg.items.some((item) => {
          if (item.type !== 'terminal') return false
          const data = item.data as TerminalItemData
          return data.attachAgentName === 'api-owner-clicked' && data.sandboxBackend === 'microvm'
        }),
      ),
    )
    expect(added).toBeTruthy()
    expect(column.activeTabId).toBe(added!.id)
    expect(useTabsStore.getState().tabs.some((tab) => tab.id === added!.id)).toBe(false)
  })

  it('the switch is read at each click: on again, the panel opens and the list doesn’t', async () => {
    seedTabs(0, 1)
    renderBar(0)
    await openPlus()
    expect(useContextMenuStore.getState().isOpen).toBe(true)
    expect(document.querySelector('[data-plus-menu]')).toBeNull()
    await act(async () => useContextMenuStore.getState().close())
    act(() => setLocalFlag(NEW_PLUS_MENU_KEY, true, true))
    const add = await openPlus()
    const panel = await waitFor(() => document.querySelector('[data-plus-menu]') ?? Promise.reject(new Error('no panel')))
    expect(useContextMenuStore.getState().isOpen).toBe(false)
    // The + names the panel it opened, while it is open.
    expect(add.getAttribute('aria-controls')).toBe(panel.id)
    expect(panel.id).not.toBe('')
    await openPlus()
    expect(add.hasAttribute('aria-controls')).toBe(false)
  })

  it('nothing chosen yet on this computer: the panel', async () => {
    localStorage.clear()
    seedTabs(0, 1)
    renderBar(0)
    await openPlus()
    await waitFor(() => expect(document.querySelector('[data-plus-menu]')).toBeTruthy())
  })

  it('from the dock: above the button, no Board, no sandbox and no chord on an agent, the drawer apps last; the dock is told', async () => {
    noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1', 'sandbox-microvm-v1', 'board-file-v1'])
    usePresetsStore.setState({ presets: [preset({ id: 'claude', label: 'Claude' })], presetsLoaded: true })
    const openApp = vi.fn()
    const told: boolean[] = []
    const show = vi.spyOn(useContextMenuStore.getState(), 'show')
    const button = document.createElement('button')
    button.getBoundingClientRect = () => ({ left: 300, top: 700, right: 340, bottom: 740, width: 40, height: 40, x: 300, y: 700, toJSON: () => ({}) }) as DOMRect
    const done = openOldPlusList({ currentTarget: button, altKey: true } as unknown as React.MouseEvent<HTMLElement>, {
      room: primaryRoom(),
      prefer: 'up',
      extraApps: [{ id: 'app:files', label: 'Files' }],
      target: () => ({ group: 0, cwd: '/ws', openApp }),
      onOpenChange: (o) => told.push(o),
    })
    await waitFor(() => expect(useContextMenuStore.getState().isOpen).toBe(true))
    const items = useContextMenuStore.getState().items
    expect(items.map((i) => i.label)).toEqual(['Terminal', 'New File', 'Browser', 'Design', 'Mobile', 'Changes', '', 'Claude', '', 'Files'])
    expect(items.find((i) => i.label === 'Claude')).toMatchObject({ shortcut: undefined })
    expect(items.find((i) => i.label === 'Claude')?.hint).toBeUndefined()
    // Its bottom edge the panel's gap over the button; it stands there by its own drawn height.
    expect(show.mock.calls[0][1]).toBe(700 - 4)
    expect(show.mock.calls[0][3]).toEqual({ above: true })
    expect(told).toEqual([true])
    await act(async () => useContextMenuStore.getState().selectItem('app:files'))
    await done
    expect(openApp).toHaveBeenCalledWith('app:files')
    expect(told).toEqual([true, false])
    show.mockRestore()
  })

  it('the workspace tour’s step on the +: it finds this list as it finds the panel, and closes it when it moves on', async () => {
    const step = tourWorkspace().steps.find((s) => s.id === 'new-tab')!
    seedTabs(0, 1)
    renderBar(0)
    expect(document.querySelector(step.opened!)).toBeNull()
    await openPlus()
    expect(document.querySelector(step.opened!)).toBeTruthy()
    await act(async () => step.close!())
    expect(useContextMenuStore.getState().isOpen).toBe(false)
    expect(document.querySelector(step.opened!)).toBeNull()
    // Only its own: a menu that took its place stays, even before the list has noticed.
    await openPlus()
    await act(async () => {
      void useContextMenuStore.getState().show(0, 0, [{ id: 'x', label: 'Took its place' }])
      step.close!()
      expect(useContextMenuStore.getState().items.map((i) => i.label)).toEqual(['Took its place'])
    })
    expect(useContextMenuStore.getState().items.map((i) => i.label)).toEqual(['Took its place'])
    await act(async () => useContextMenuStore.getState().close())
    // And one opened from somewhere else.
    await act(async () => void useContextMenuStore.getState().show(0, 0, [{ id: 'x', label: 'Another menu' }]))
    await act(async () => step.close!())
    expect(useContextMenuStore.getState().isOpen).toBe(true)
    await act(async () => useContextMenuStore.getState().close())
    act(() => setLocalFlag(NEW_PLUS_MENU_KEY, true, true))
    await openPlus()
    await waitFor(() => expect(document.querySelector(step.opened!)).toBeTruthy())
    await act(async () => step.close!())
    expect(document.querySelector(step.opened!)).toBeNull()
  })

  it('from the dock at 150 % zoom: the list’s foot sits just above the button, and Changes is asked about', async () => {
    const get = vi.spyOn(daemonCli, 'daemonCliGet').mockImplementation((async (_s: unknown, route: string) => (route === 'git/info' ? { isRepo: true, gitAvailable: true, changedFiles: 2, untrackedFiles: 0 } : {})) as never)
    window.__k2Zoom = 1.5
    try {
      usePresetsStore.setState({ presets: [], presetsLoaded: true })
      const button = document.createElement('button')
      button.getBoundingClientRect = () => ({ left: 300, top: 900, right: 360, bottom: 960, width: 60, height: 60, x: 300, y: 900, toJSON: () => ({}) }) as DOMRect
      const done = openOldPlusList({ currentTarget: button, altKey: false } as unknown as React.MouseEvent<HTMLElement>, { room: primaryRoom(), prefer: 'up', target: () => ({ group: 0, cwd: '/dock' }) })
      await waitFor(() => expect(useContextMenuStore.getState().isOpen).toBe(true))
      const { x, y, items } = useContextMenuStore.getState()
      expect(x).toBe(200)
      // Where its foot stands: the panel's gap over the button, by its own drawn height.
      expect([y, useContextMenuStore.getState().above, items.length > 0]).toEqual([600 - 4, true, true])
      await waitFor(() => expect(useContextMenuStore.getState().items.find((i) => i.id === 'changes')?.enabled).not.toBe(false))
      await act(async () => useContextMenuStore.getState().close())
      await done
    } finally {
      window.__k2Zoom = undefined
      get.mockRestore()
    }
  })

  for (const boxes of ['window px', 'CSS px'] as const)
    for (const zoom of [1, 1.5, 2])
      it(`at ${zoom * 100} %, where the engine reports boxes in ${boxes}: under the tab bar’s +, above the dock’s`, async () => {
        const k = boxes === 'window px' ? zoom : 1
        const html = document.documentElement
        vi.spyOn(html, 'offsetWidth', 'get').mockReturnValue(1000)
        const box = vi.spyOn(html, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 1000 * k, 1000 * k))
        window.__k2Zoom = zoom
        applyAppZoomToDocument(zoom)
        try {
          usePresetsStore.setState({ presets: [], presetsLoaded: true })
          const button = document.createElement('button')
          button.getBoundingClientRect = () => new DOMRect(400 * k, 700 * k, 40 * k, 40 * k)
          for (const prefer of ['down', 'up'] as const) {
            const done = openOldPlusList({ currentTarget: button, altKey: false } as unknown as React.MouseEvent<HTMLElement>, { room: primaryRoom(), prefer, target: () => ({ group: 0, cwd: '/ws' }) })
            await waitFor(() => expect(useContextMenuStore.getState().isOpen).toBe(true))
            const { x, y, items } = useContextMenuStore.getState()
            // Under the tab bar's +; over the dock's, its foot the panel's gap above it.
            expect([prefer, x, y, useContextMenuStore.getState().above, items.length > 0]).toEqual([prefer, 400, prefer === 'down' ? 740 : 700 - 4, prefer === 'up', true])
            await act(async () => useContextMenuStore.getState().close())
            await done
          }
        } finally {
          window.__k2Zoom = undefined
          applyAppZoomToDocument(1)
          box.mockRestore()
          vi.restoreAllMocks()
        }
      })

  describe('its life: it ends with the + and with what it was opened for', () => {
    const LISTENED = ['keydown', 'keyup', 'click', 'blur']
    /** The list's window listeners still there. */
    let held: Array<[string, unknown]>
    const lists = (): string[] => held.map(([t]) => t).sort()
    let loaded: () => void
    beforeEach(() => {
      held = []
      presses.taken = 0
      const [add, remove] = [window.addEventListener.bind(window), window.removeEventListener.bind(window)]
      vi.spyOn(window, 'addEventListener').mockImplementation(((t: string, fn: never, o: never) => {
        // The Option followers: added in the capture phase (blur: none) by this list alone while it's open.
        if (LISTENED.includes(t) && String(new Error().stack).includes('old-plus-list.tsx')) held.push([t, fn])
        add(t, fn, o)
      }) as never)
      vi.spyOn(window, 'removeEventListener').mockImplementation(((t: string, fn: never, o: never) => {
        held = held.filter(([a, b]) => a !== t || b !== fn)
        remove(t, fn, o)
      }) as never)
      useTabsStore.setState({ activeProjectId: 'p', activeWorkspaceId: 'w1' })
      seedTabs(0, 1)
    })
    afterEach(() => {
      vi.restoreAllMocks()
      useTabsStore.setState({ activeProjectId: null, activeWorkspaceId: null })
    })

    const slowPresets = (): void =>
      usePresetsStore.setState({
        presetsLoaded: false,
        fetchPresets: () => new Promise<void>((r) => (loaded = () => void (usePresetsStore.setState({ presetsLoaded: true }), r()))),
      })
    /** The room shows another workspace (it reads which from its tabs). */
    const moveTo = (workspace: string): void => {
      useTabsStore.setState({ activeProjectId: 'p', activeWorkspaceId: workspace, activeWorkspaceKey: `p:${workspace}` })
    }
    const isOpen = (): boolean => useContextMenuStore.getState().isOpen

    it('guard: the + goes while the agents load: nothing opens and nothing is left listening', async () => {
      slowPresets()
      const view = renderBar(0)
      await openPlus()
      view.unmount()
      await act(async () => loaded())
      expect([isOpen(), lists()]).toEqual([false, []])
    })

    it('guard: the + goes while the list is open: the list closes and stops listening', async () => {
      usePresetsStore.setState({ presetsLoaded: true })
      const view = renderBar(0)
      await openPlus()
      expect([isOpen(), lists()]).toEqual([true, [...LISTENED].sort()])
      await act(async () => view.unmount())
      expect([isOpen(), lists()]).toEqual([false, []])
    })

    it('guard: another workspace while the agents load: nothing opens; while the list is open: it closes', async () => {
      slowPresets()
      renderBar(0)
      await openPlus()
      act(() => moveTo('w2'))
      await act(async () => loaded())
      expect(isOpen()).toBe(false)
      await openPlus()
      expect(isOpen()).toBe(true)
      await act(async () => moveTo('w3'))
      expect([isOpen(), lists()]).toEqual([false, []])
    })

    it('guard: another server while the list is open: it closes', async () => {
      usePresetsStore.setState({ presetsLoaded: true })
      renderBar(0)
      await openPlus()
      try {
        await act(async () => useConnectHostStore.setState({ activeHost: { id: 'b', label: 'b', hostname: '127.0.0.1', port: 2, username: 'ana', token: '' } as never }))
        expect(isOpen()).toBe(false)
      } finally {
        act(() => useConnectHostStore.setState({ activeHost: 'local' }))
      }
    })

    it('guard: "New + menu" turned on while the agents load: the panel alone, never both', async () => {
      slowPresets()
      renderBar(0)
      await openPlus()
      const first = loaded
      act(() => setLocalFlag(NEW_PLUS_MENU_KEY, true, true))
      await openPlus()
      await act(async () => {
        first()
        loaded()
      })
      await waitFor(() => expect(document.querySelector('[data-plus-menu]')).toBeTruthy())
      expect(isOpen()).toBe(false)
    })

    it('guard: a second click while the agents load opens one list, and one click’s listeners', async () => {
      slowPresets()
      renderBar(0)
      await openPlus()
      const first = loaded
      await openPlus()
      await act(async () => {
        first()
        loaded()
      })
      expect([isOpen(), lists()]).toEqual([true, [...LISTENED].sort()])
    })

    it('guard: a Board made after the window moved on isn’t opened there; it says where it is', async () => {
      noteServerVersion(LOCAL_HOME_HOST, null, ['board-file-v1', 'mobile-sim-v1'])
      usePresetsStore.setState({ presetsLoaded: true })
      let made: (v: unknown) => void = () => {}
      const post = vi.spyOn(daemonCli, 'daemonCliPost').mockImplementation((async (_s: unknown, route: string, _b: unknown, opts?: { onSent?: () => void }) => {
        // Gone out, as the request layer says just before it sends.
        opts?.onSent?.()
        if (route === 'board/file/create') return new Promise((r) => (made = r))
        if (route === 'fs/untitled-name') return { name: 'Untitled.k5board', path: '/ws/Untitled.k5board' }
        return {}
      }) as never)
      renderBar(0)
      await openPlus()
      const before = useTabsStore.getState().tabs.length
      await act(async () => void fireEvent.click(screen.getByRole('button', { name: /Board/ })))
      await waitFor(() => expect(post.mock.calls.some((c) => c[1] === 'board/file/create')).toBe(true))
      act(() => moveTo('w2'))
      await act(async () => made({ path: '/ws/Untitled.k5board', name: 'Untitled.k5board' }))
      await waitFor(() => expect(useToastStore.getState().toasts.map((t) => t.message)).toEqual(['Made /ws/Untitled.k5board on this computer.']))
      expect(useTabsStore.getState().tabs).toHaveLength(before)
      // One press for the whole of it, taken at the click on the +.
      expect(presses.taken).toBe(1)
    })
  })

  it('guard: after the click it asks the press, never the live room, where to read and make (Changes, only shown, asks the room’s own scope)', () => {
    const src = readFileSync(join(process.cwd(), 'src/renderer/components/PlusMenu/old-plus-list.tsx'), 'utf8')
    const uses = src.match(/[^\n]*\broom\.scope\b[^\n]*/g) ?? []
    expect(uses.filter((l) => !/(cachedChangesMenuState|probeChangesMenuState)\(room\.scope, press\.cwd\)/.test(l))).toEqual([])
    expect(uses.length).toBe(2)
  })
})
