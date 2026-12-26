// @vitest-environment jsdom
// Cmd+K on Home: picking an agent shows that agent. Home shows only its own
// rows, so an agent that is not a Home row opens on the Agents page (it used
// to be selected under Home, where nothing showed it). A Home row opens on
// Home, as clicking the row does, and a remote room on screen gives way.
//
// Real stores (projects, homes, connect host, Grok Bots, page view, focus
// groups); the projects store's select actions only set the selection.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

const h = vi.hoisted(() => ({
  open: vi.fn(),
  showPrimary: vi.fn(),
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/lib/daemon-settings', () => ({
  settingsGet: vi.fn(async () => ({})),
  settingsUpdate: vi.fn(async () => undefined),
}))
vi.mock('@/stores/home-rooms', async () => {
  const { create } = await import('zustand')
  const useHomeRoomsStore = create<{ shown: string | null }>(() => ({ shown: null }))
  h.open.mockImplementation(async (row: { address: string }) => {
    useHomeRoomsStore.setState({ shown: row.address })
    return {}
  })
  h.showPrimary.mockImplementation(() => useHomeRoomsStore.setState({ shown: null }))
  return {
    homeRooms: { open: h.open, showPrimary: h.showPrimary, store: useHomeRoomsStore },
    useHomeRoomsStore,
  }
})

import CommandPalette from './CommandPalette'
import { GLASS_PICKED_NO_EDGE, SECOND_LINE } from './palette-row-parts'
import { __resetPageSelectionForTests, installPageSelectionMemory } from '@/lib/page-selection'
import { openHomeRow } from '@/lib/home-open'
import { useRemoteRoomsPreviewStore } from '@/lib/remote-rooms-preview'
import { useCommandPaletteStore } from '@/stores/command-palette'
import { usePageViewStore } from '@/stores/page-view'
import { useHomesStore, type HomeRow } from '@/stores/homes'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { useProjectsStore } from '@/stores/projects'
import { useGrokBotsStore } from '@/stores/grokbots'
import { useHomeRoomsStore } from '@/stores/home-rooms'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { useSettingsStore } from '@/stores/settings'
import { isNoBlur, scrimBlurIn } from '@/test-utils/scrim-blur'

const remoteHost: ConnectHost = { id: 'b', label: 'B box', hostname: 'b.k2.dev', port: 443, secure: true, token: 'tok' } as ConnectHost

const rowA: HomeRow = { address: 'alpha::local', workspaceId: 'pa', label: 'Alpha' }
const rowB: HomeRow = { address: 'bee::local', workspaceId: 'pb', label: 'Bee' }
const rowRemote: HomeRow = { address: 'zed::b.k2.dev', workspaceId: null, label: 'Zed' }

const project = (id: string, handle: string) => ({
  id,
  name: handle,
  path: `/ws/${handle}`,
  handle,
  color: '#888888',
  focusGroupId: null,
  iconUrl: null,
  workspaces: [{ id: `${id}-main`, name: 'main', type: 'main', navVisible: 0, worktreePath: null }],
})

let uninstall: (() => void) | null = null

function active(): { projectId: string | null; workspaceId: string | null } {
  const s = useProjectsStore.getState()
  return { projectId: s.activeProjectId, workspaceId: s.activeWorkspaceId }
}

function page(): string {
  return usePageViewStore.getState().page
}

/** Open the palette, type `query`, press Enter on the first result. */
function pick(query: string): void {
  act(() => useCommandPaletteStore.getState().open())
  const input = screen.getByPlaceholderText(/Search agents/)
  fireEvent.change(input, { target: { value: query } })
  fireEvent.keyDown(input, { key: 'Enter' })
}

beforeEach(() => {
  __resetPageSelectionForTests()
  h.open.mockClear()
  h.showPrimary.mockClear()
  useHomeRoomsStore.setState({ shown: null })
  useRemoteRoomsPreviewStore.setState({ enabled: true })
  useSettingsStore.setState({ workspaceSwitchFocus: 'composer', settingsOpen: false })
  useGrokBotsStore.setState({ open: null } as never)
  useFocusGroupsStore.setState({ focusGroups: [], focusGroupsEnabled: false } as never)
  useCommandPaletteStore.setState({ isOpen: false })
  useConnectHostStore.setState({ hosts: [remoteHost], activeHost: 'local', connectionStatus: 'connected' } as never)
  useProjectsStore.setState({
    projects: [project('pa', 'alpha'), project('pb', 'bee'), project('pc', 'cee')],
    activeProjectId: null,
    activeWorkspaceId: null,
    setActiveProject: (id: string | null) =>
      useProjectsStore.setState({ activeProjectId: id, activeWorkspaceId: id ? `${id}-main` : null }),
    setActiveWorkspace: (projectId: string, workspaceId: string) =>
      useProjectsStore.setState({ activeProjectId: projectId, activeWorkspaceId: workspaceId }),
  } as never)
  // Home holds A and B (both on this computer) and a remote agent; C is
  // only on Agents.
  useHomesStore.setState({ homes: [{ id: 'h1', name: 'Home', rows: [rowA, rowB, rowRemote] }], selectedId: 'h1' } as never)
  usePageViewStore.getState().setPage('agents')
  uninstall = installPageSelectionMemory()
  render(<CommandPalette />)
})

afterEach(() => {
  cleanup()
  uninstall?.()
  uninstall = null
})

describe('Cmd+K on Home', () => {
  it('an agent that is not on Home opens on the Agents page, selected', () => {
    usePageViewStore.getState().setPage('home')
    openHomeRow(rowB)
    expect(active().projectId).toBe('pb')

    pick('cee')

    expect(page()).toBe('agents')
    expect(active()).toEqual({ projectId: 'pc', workspaceId: 'pc-main' })
    expect(useCommandPaletteStore.getState().isOpen).toBe(false)
    // Home keeps its own selection for when the person goes back.
    usePageViewStore.getState().setPage('home')
    expect(active().projectId).toBe('pb')
  })

  it('an agent that is not on Home, picked while a remote Home room is shown, still opens on Agents', () => {
    usePageViewStore.getState().setPage('home')
    openHomeRow(rowRemote)
    expect(useHomeRoomsStore.getState().shown).toBe(rowRemote.address)

    pick('cee')

    expect(page()).toBe('agents')
    expect(active().projectId).toBe('pc')
    // Agents never closes Home's remote room.
    expect(useHomeRoomsStore.getState().shown).toBe(rowRemote.address)
  })

  it('a Home agent opens on Home, as clicking its row does', () => {
    usePageViewStore.getState().setPage('home')
    openHomeRow(rowA)

    pick('bee')

    expect(page()).toBe('home')
    expect(active()).toEqual({ projectId: 'pb', workspaceId: 'pb-main' })
  })

  it('a Home agent picked while a remote room or a Grok Bot chat covers Home gives the room back', () => {
    usePageViewStore.getState().setPage('home')
    openHomeRow(rowRemote)
    pick('alpha')
    expect(page()).toBe('home')
    expect(active().projectId).toBe('pa')
    expect(useHomeRoomsStore.getState().shown).toBe(null)

    useGrokBotsStore.getState().openChat({ hostKey: 'local', agentId: 'g1' })
    pick('bee')
    expect(page()).toBe('home')
    expect(active().projectId).toBe('pb')
    expect(useGrokBotsStore.getState().open).toBe(null)
  })
})

describe('Cmd+K elsewhere', () => {
  it('on Agents it selects the agent there', () => {
    useProjectsStore.getState().setActiveProject('pa')
    pick('cee')
    expect(page()).toBe('agents')
    expect(active().projectId).toBe('pc')
  })

  it('on a page without a room (Tickets) it goes to Agents with the agent', () => {
    useProjectsStore.getState().setActiveProject('pa')
    usePageViewStore.getState().setPage('feedback')
    pick('cee')
    expect(page()).toBe('agents')
    expect(active().projectId).toBe('pc')
  })
})

describe('the palette from the Home nav (K2 Design: the ⌘K field)', () => {
  const sections = (): string[] => Array.from(document.querySelectorAll('[data-palette-section]')).map((el) => el.textContent ?? '')
  const projectsShown = (): string[] =>
    Array.from(document.querySelectorAll('[data-palette-project]')).map((el) => el.getAttribute('data-palette-project') ?? '')

  it('on Home, the current group’s agents rank first, under “In <group>”, then the rest', () => {
    useProjectsStore.setState({ projects: [project('pc', 'cee'), project('pa', 'alpha'), project('pb', 'bee')] } as never)
    usePageViewStore.getState().setPage('home')
    act(() => useCommandPaletteStore.getState().open())
    expect(sections()).toEqual(['In Home', 'Workspaces'])
    expect(projectsShown()).toEqual(['pa', 'pb', 'pc'])
    // Enter picks the first: an agent of this group.
    fireEvent.keyDown(screen.getByPlaceholderText(/Search agents/), { key: 'Enter' })
    expect(active().projectId).toBe('pa')
  })

  it('off Home too, Home’s agents come first, then the rest in their own order', () => {
    useProjectsStore.setState({ projects: [project('pc', 'cee'), project('pa', 'alpha'), project('pb', 'bee')] } as never)
    act(() => useCommandPaletteStore.getState().open())
    expect(sections()).toEqual(['In Home', 'Workspaces'])
    expect(projectsShown()).toEqual(['pa', 'pb', 'pc'])
  })

  it('opens with the text the field carried over, the caret after it', async () => {
    usePageViewStore.getState().setPage('home')
    act(() => useCommandPaletteStore.getState().open('be'))
    const input = screen.getByPlaceholderText(/Search agents/) as HTMLInputElement
    expect(input.value).toBe('be')
    expect(projectsShown()).toEqual(['pb'])
    await act(async () => {
      await new Promise((r) => requestAnimationFrame(() => r(null)))
    })
    expect(document.activeElement).toBe(input)
    expect([input.selectionStart, input.selectionEnd]).toEqual([2, 2])
    // Closing drops the text: the next open (⌘K) starts empty.
    act(() => useCommandPaletteStore.getState().close())
    act(() => useCommandPaletteStore.getState().toggle())
    expect((screen.getByPlaceholderText(/Search agents/) as HTMLInputElement).value).toBe('')
  })
})

// ⌘K over a live terminal or a streaming chat: the scrim dims and never
// blurs, or the whole window re-blurs every frame. Glass already drew none.
describe('Cmd+K scrim', () => {
  it('dims without a blur in Terminal and in Glass', () => {
    act(() => useCommandPaletteStore.getState().open())
    const scrim = screen.getByPlaceholderText(/Search agents/).closest('[data-scrim]') as HTMLElement
    expect(scrim).not.toBeNull()
    for (const style of ['terminal', 'glass'] as const) {
      const { inline, drawn } = scrimBlurIn(style, scrim)
      expect(inline, style).toBe('')
      expect(isNoBlur(drawn), `${style}: ${drawn}`).toBe(true)
    }
  })
})

describe('the picked row', () => {
  const SWAP = '[--color-text-muted:var(--color-on-accent)]'
  const FILL = 'bg-[var(--color-accent-fill)]'

  // jsdom can't scroll; the palette scrolls the picked row into view.
  const scroll = Element.prototype.scrollIntoView
  beforeEach(() => { Element.prototype.scrollIntoView = () => {} })
  afterEach(() => { Element.prototype.scrollIntoView = scroll })

  it('guard: every word on it is the ink made for its fill, and the other rows keep the page’s quiet text', () => {
    act(() => useCommandPaletteStore.getState().open())
    const paths = Array.from(document.querySelectorAll<HTMLElement>('[data-palette-project] [data-palette-line]'))
    expect(paths).toHaveLength(3)
    const rows = paths.map((p) => p.closest<HTMLElement>('[data-palette-project]')!)
    fireEvent.mouseMove(rows[1], { clientX: 10, clientY: 10 })
    for (const [i, p] of paths.entries()) {
      expect(p.className).toContain('text-[var(--color-text-muted)]')
      expect(p.getAttribute('style')).toBeNull()
      expect(p.parentElement!.classList.contains(SWAP)).toBe(i === 1)
      expect(rows[i].classList.contains(FILL)).toBe(i === 1)
    }
  })

  it('guard: the icon beside an address keeps the page’s ink on the page’s ground', () => {
    act(() => useCommandPaletteStore.getState().open())
    fireEvent.change(screen.getByPlaceholderText(/Search agents/), { target: { value: 'https://example.com' } })
    const words = screen.getByText('Open in browser tab').parentElement!
    const tile = words.previousElementSibling as HTMLElement
    expect(words.classList.contains(SWAP)).toBe(true)
    expect(words.parentElement!.classList.contains(FILL)).toBe(true)
    expect(tile.style.background).toBe('var(--color-bg)')
    expect(tile.className).toContain('text-[var(--color-text-primary)]')
    expect(tile.classList.contains(SWAP)).toBe(false)
  })
})

// Cmd+K lists Home's agents (every group, other servers too) and opens
// them on Home, on their group, from any page.
describe('Home’s agents in the palette', () => {
  const rowCee: HomeRow = { address: 'cee::local', workspaceId: 'pc', label: 'Cee' }
  const homeRows = (): string[] =>
    Array.from(document.querySelectorAll('[data-palette-home-row]')).map((el) => el.getAttribute('data-palette-home-row') ?? '')
  const sections = (): string[] => Array.from(document.querySelectorAll('[data-palette-section]')).map((el) => el.textContent ?? '')

  beforeEach(() => {
    useHomesStore.setState({
      homes: [
        { id: 'h1', name: 'Home', rows: [rowA, rowB, rowRemote] },
        { id: 'h2', name: 'Second', rows: [rowCee, rowB] },
      ],
      selectedId: 'h1',
    } as never)
  })

  it('guard: lists every group’s agents first, each once, then this server’s others; another server’s row says which server', () => {
    useProjectsStore.setState({ projects: [project('pa', 'alpha'), project('pb', 'bee'), project('pc', 'cee'), project('pd', 'dee')] } as never)
    act(() => useCommandPaletteStore.getState().open())
    expect(sections()).toEqual(['In Home', 'In Second', 'Workspaces'])
    expect(homeRows()).toEqual(['alpha::local', 'bee::local', 'zed::b.k2.dev', 'cee::local'])
    expect(Array.from(document.querySelectorAll('[data-palette-project]')).map((el) => el.getAttribute('data-palette-project'))).toEqual(['pa', 'pb', 'pc', 'pd'])
    const zed = document.querySelector('[data-palette-home-row="zed::b.k2.dev"]')!
    expect(zed.querySelector('[data-palette-place]')?.textContent).toBe('B box')
    // Agents from two servers: every agent row names its server.
    expect(Array.from(document.querySelectorAll('[data-palette-place]')).map((e) => e.textContent)).toEqual([
      'This computer', 'This computer', 'B box', 'This computer', 'This computer',
    ])
  })

  it('guard: finds another server’s agent by that server’s name', () => {
    act(() => useCommandPaletteStore.getState().open())
    fireEvent.change(screen.getByPlaceholderText(/Search agents/), { target: { value: 'b box' } })
    expect(homeRows()).toEqual(['zed::b.k2.dev'])
  })

  it('guard: from Agents, a Home agent in another group opens on Home, on that group, selected', () => {
    useProjectsStore.getState().setActiveProject('pa')
    pick('cee')
    expect(page()).toBe('home')
    expect(useHomesStore.getState().selectedId).toBe('h2')
    expect(active()).toEqual({ projectId: 'pc', workspaceId: 'pc-main' })
    expect(useCommandPaletteStore.getState().isOpen).toBe(false)
  })

  it('guard: an agent in several groups stays on the current group', () => {
    useHomesStore.getState().selectHome('h2')
    usePageViewStore.getState().setPage('feedback')
    pick('bee')
    expect(page()).toBe('home')
    expect(useHomesStore.getState().selectedId).toBe('h2')
    expect(active().projectId).toBe('pb')
  })

  it('guard: an agent in several groups, none of them current, opens on the first that has it', () => {
    useHomesStore.setState({
      homes: [
        { id: 'h1', name: 'Home', rows: [rowA] },
        { id: 'h2', name: 'Second', rows: [rowCee, rowB] },
        { id: 'h3', name: 'Third', rows: [rowB] },
      ],
      selectedId: 'h1',
    } as never)
    pick('bee')
    expect(useHomesStore.getState().selectedId).toBe('h2')
    expect(active().projectId).toBe('pb')
  })

  it('guard: another server’s agent opens its room on Home, from any page', () => {
    usePageViewStore.getState().setPage('feedback')
    pick('zed')
    expect(page()).toBe('home')
    expect(useHomesStore.getState().selectedId).toBe('h1')
    expect(h.open).toHaveBeenCalledTimes(1)
    expect(useHomeRoomsStore.getState().shown).toBe(rowRemote.address)
  })

  it('guard: an agent that isn’t on Home still opens on the Agents page', () => {
    useProjectsStore.setState({ projects: [project('pa', 'alpha'), project('pb', 'bee'), project('pc', 'cee'), project('pd', 'dee')] } as never)
    usePageViewStore.getState().setPage('home')
    pick('dee')
    expect(page()).toBe('agents')
    expect(useHomesStore.getState().selectedId).toBe('h1')
    expect(active().projectId).toBe('pd')
  })

  it('guard: the arrow keys walk from the Home section into the server list, and Enter opens the picked row', () => {
    useProjectsStore.setState({ projects: [project('pa', 'alpha'), project('pb', 'bee'), project('pc', 'cee'), project('pd', 'dee')] } as never)
    const scroll = Element.prototype.scrollIntoView
    Element.prototype.scrollIntoView = () => {}
    try {
      act(() => useCommandPaletteStore.getState().open())
      const input = screen.getByPlaceholderText(/Search agents/)
      for (let i = 0; i < 4; i++) fireEvent.keyDown(input, { key: 'ArrowDown' })
      const picked = document.querySelectorAll('[data-picked]')
      expect(picked).toHaveLength(1)
      expect(picked[0].getAttribute('data-palette-project')).toBe('pd')
      fireEvent.keyDown(input, { key: 'ArrowUp' })
      expect(document.querySelector('[data-picked]')?.getAttribute('data-palette-home-row')).toBe('cee::local')
      fireEvent.keyDown(input, { key: 'Enter' })
      expect(page()).toBe('home')
      expect(useHomesStore.getState().selectedId).toBe('h2')
      expect(active().projectId).toBe('pc')
    } finally {
      Element.prototype.scrollIntoView = scroll
    }
  })
})

// The server's name on another server's row, the pointer and the scroll.
describe('the palette’s rows, read and walked', () => {
  const scroll = Element.prototype.scrollIntoView
  let scrolled: Element[] = []
  beforeEach(() => {
    scrolled = []
    Element.prototype.scrollIntoView = function (this: Element) { scrolled.push(this) }
  })
  afterEach(() => { Element.prototype.scrollIntoView = scroll })
  const pickedRow = (): Element | null => document.querySelector('[data-picked]')
  const input = (): HTMLElement => screen.getByPlaceholderText(/Search agents/)

  const line = (sel: string): HTMLElement => document.querySelector(`${sel} [data-palette-line]`) as HTMLElement

  it('guard: with agents from two servers, every agent row says its server first, this one’s by its name, then the folder', () => {
    act(() => useCommandPaletteStore.getState().open())
    const zed = line('[data-palette-home-row="zed::b.k2.dev"]')
    const alpha = line('[data-palette-home-row="alpha::local"]')
    const cee = line('[data-palette-project="pc"]')
    expect(document.querySelector('[data-machine-chip]')).toBeNull()
    for (const l of [zed, alpha, cee]) expect(l.className).toBe(SECOND_LINE)
    expect(zed.textContent).toBe('B box')
    expect(alpha.textContent).toBe('This computer\u00a0·\u00a0/ws/alpha')
    expect(cee.textContent).toBe('This computer\u00a0·\u00a0/ws/cee')
    // The server icon before the name, in the line's own ink.
    for (const l of [zed, alpha]) expect(l.querySelector('[data-palette-place] svg')?.getAttribute('stroke')).toBe('currentColor')
    // Each row's accessible name: the agent and its server.
    expect(document.querySelector('[data-palette-home-row="zed::b.k2.dev"]')?.getAttribute('aria-label')).toBe('Zed, B box')
    expect(document.querySelector('[data-palette-project="pc"]')?.getAttribute('aria-label')).toBe('cee, This computer')
  })

  it('guard: with every agent on one server, the line is the folder alone, its end kept, the whole folder in the tip', () => {
    useHomesStore.setState({ homes: [{ id: 'h1', name: 'Home', rows: [rowA, rowB] }], selectedId: 'h1' } as never)
    act(() => useCommandPaletteStore.getState().open())
    const alpha = line('[data-palette-home-row="alpha::local"]')
    expect(alpha.textContent).toBe('/ws/alpha')
    expect(alpha.querySelector('[data-palette-place]')).toBeNull()
    // Shortened at its start, never its end: right to left outside, the
    // path itself left to right.
    const folder = alpha.querySelector('[data-palette-folder]') as HTMLElement
    expect(folder.getAttribute('dir')).toBe('rtl')
    expect(folder.firstElementChild?.getAttribute('dir')).toBe('ltr')
    expect(document.querySelector('[data-palette-home-row="alpha::local"]')?.getAttribute('title')).toBe('/ws/alpha')
    expect(document.querySelector('[data-palette-home-row="alpha::local"]')?.getAttribute('aria-label')).toBe('alpha')
  })

  it('guard: no match says so where the rows’ words start, with the typed text in quotes, and hides the keys to pick', () => {
    act(() => useCommandPaletteStore.getState().open())
    fireEvent.change(input(), { target: { value: 'zzzz' } })
    const empty = document.querySelector('[data-palette-empty]') as HTMLElement
    expect(empty.textContent).toBe('No agent or workspace matches “zzzz”.')
    expect(empty.className).toContain('pl-[52px]')
    expect(empty.className).not.toContain('text-center')
    expect(screen.queryByText('navigate')).toBeNull()
    expect(screen.queryByText('select')).toBeNull()
    fireEvent.change(input(), { target: { value: 'alpha' } })
    expect(screen.getByText('navigate')).toBeTruthy()
  })

  it('guard: the picked row drops its edge in Glass only (Terminal keeps the bar)', () => {
    act(() => useCommandPaletteStore.getState().open())
    const rows = Array.from(document.querySelectorAll('[data-palette-home-row]'))
    expect(rows[0].className).toContain(GLASS_PICKED_NO_EDGE)
    expect(rows[1].className).not.toContain(GLASS_PICKED_NO_EDGE)
    expect(GLASS_PICKED_NO_EDGE.startsWith('[html[data-style=glass]_&]:')).toBe(true)
  })

  it('guard: the typed words are marked in the name; scattered letters are not', () => {
    act(() => useCommandPaletteStore.getState().open())
    fireEvent.change(input(), { target: { value: 'lph' } })
    const marked = Array.from(document.querySelectorAll('[data-palette-match]')).map((m) => m.textContent)
    expect(marked).toEqual(['lph'])
    fireEvent.change(input(), { target: { value: 'aha' } })
    expect(document.querySelector('[data-palette-home-row="alpha::local"]')).not.toBeNull()
    expect(document.querySelectorAll('[data-palette-match]')).toHaveLength(0)
  })

  it('guard: a mouse event without movement picks nothing; a move picks the row under the pointer', () => {
    act(() => useCommandPaletteStore.getState().open())
    const rows = Array.from(document.querySelectorAll('[data-palette-home-row]'))
    fireEvent.mouseMove(rows[0], { clientX: 40, clientY: 40 })
    expect(pickedRow()).toBe(rows[0])
    fireEvent.keyDown(input(), { key: 'ArrowDown' })
    fireEvent.keyDown(input(), { key: 'ArrowDown' })
    expect(pickedRow()).toBe(rows[2])
    // The list scrolled under the resting pointer: same spot, another row.
    fireEvent.mouseEnter(rows[1])
    fireEvent.mouseOver(rows[1], { clientX: 40, clientY: 40 })
    fireEvent.mouseMove(rows[1], { clientX: 40, clientY: 40 })
    expect(pickedRow()).toBe(rows[2])
    // The pointer really moves.
    fireEvent.mouseMove(rows[1], { clientX: 40, clientY: 44 })
    expect(pickedRow()).toBe(rows[1])
  })

  it('guard: the first row of a section brings its heading into view with it', () => {
    act(() => useCommandPaletteStore.getState().open())
    const heads = Array.from(document.querySelectorAll('[data-palette-section]'))
    expect(heads.map((h) => h.textContent)).toEqual(['In Home', 'Workspaces'])
    for (let i = 0; i < 3; i++) fireEvent.keyDown(input(), { key: 'ArrowDown' })
    // Row 4 is cee, the first of Workspaces.
    expect(pickedRow()?.getAttribute('data-palette-project')).toBe('pc')
    expect(scrolled.slice(-2)).toEqual([heads[1], pickedRow()])
    scrolled = []
    fireEvent.keyDown(input(), { key: 'ArrowUp' })
    expect(scrolled).toEqual([pickedRow()])
    for (let i = 0; i < 2; i++) fireEvent.keyDown(input(), { key: 'ArrowUp' })
    expect(pickedRow()?.getAttribute('data-palette-home-row')).toBe('alpha::local')
    expect(scrolled.slice(-2)).toEqual([heads[0], pickedRow()])
  })
})
