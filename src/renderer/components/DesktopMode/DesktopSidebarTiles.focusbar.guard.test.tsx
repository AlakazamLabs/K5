// @vitest-environment jsdom
// guard: the open tiles sidebar's focus bar (Server view, tiles on), fail
// loud:
//   - the first nine agents (pins first) as tiles, then right under them
//     the bar: the focus group picker (groups on) and the command palette
//     button (always), then the rest as rows in their own scroll area, so
//     the tiles and the bar never scroll away;
//   - with a focus group picked, the tiles stay the whole list's nine and
//     the group's other agents are the rows (TILES_FOLLOW_FOCUS_GROUP off);
//   - groups off: only the palette button, in the same place;
//   - the footer (Add, «) stays at the bottom; the old picker foot is gone.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const fake = vi.hoisted(() => ({ active: [] as unknown[], working: new Set<string>(), host: 'local' as unknown }))

vi.mock('@/components/AgentStatus/useAgentStatus', async (orig) => ({
  ...(await orig<object>()),
  useAgentStatus: (_scope: unknown, q: { projectId: string }) => ({
    heartbeat: false,
    live: null,
    working: fake.working.has(q.projectId),
    status: 'idle',
    title: '',
    workingTitle: 'Working',
  }),
}))
// The picked server, as the tiles read it (the hook's selector over the
// store's state with this host), without switching the real store's host
// (a switch starts the app's fetches).
vi.mock('@/stores/connect-host', async (orig) => {
  const real = await orig<typeof import('@/stores/connect-host')>()
  const hook = (sel: (s: unknown) => unknown) => sel({ ...real.useConnectHostStore.getState(), activeHost: fake.host })
  return { ...real, useConnectHostStore: Object.assign(hook, real.useConnectHostStore) }
})
vi.mock('@/stores/unread', async (orig) => ({ ...(await orig<object>()), useWorkspaceThreadUnread: () => null }))
vi.mock('@/lib/room-covered', async (orig) => ({ ...(await orig<object>()), useRoomCovered: () => false }))
vi.mock('@/components/Sidebar/agent-row-menu', () => ({ openAgentRowMenu: vi.fn(async () => {}) }))
vi.mock('@/components/Sidebar/ActiveBar', async (orig) => ({ ...(await orig<object>()), default: () => null, useActiveBarItems: () => fake.active }))
vi.mock('@/components/Sidebar/ProjectAvatar', async (orig) => ({
  ...(await orig<object>()),
  default: ({ projectName }: { projectName: string }) => <span data-k2-avatar="">{projectName.charAt(0)}</span>,
}))
vi.mock('@/components/Sidebar/ResizeHandle', () => ({ default: () => null }))
vi.mock('@/components/Sidebar/WorktreeDialog', () => ({ default: () => null }))
vi.mock('@/components/Sidebar/FocusGroupDropdown', () => ({ default: () => <div data-testid="focus-picker" /> }))
vi.mock('@/components/Sidebar/SidebarCollapseButton', async (orig) => ({
  ...(await orig<object>()),
  SidebarCollapseButton: () => <button type="button" data-testid="collapse" />,
}))
vi.mock('@/components/Sidebar/add-menu', async (orig) => ({ ...(await orig<object>()), AddMenu: () => null }))
vi.mock('@/components/Sidebar/Sidebar', async (orig) => ({
  ...(await orig<object>()),
  NavRowDivider: () => <hr />,
  SingleProjectItem: ({ project }: { project: { id: string } }) => <button type="button" data-agent-row="" data-testid={`row-${project.id}`} />,
}))
vi.mock('@/components/GrokBots/GrokBotRows', async (orig) => ({ ...(await orig<object>()), GrokBotSidebarSection: () => null }))
vi.mock('@/components/SetupChecklist/SetupChecklist', async (orig) => ({
  ...(await orig<object>()),
  SetupChecklist: () => null,
  SetupChecklistRailButton: () => null,
}))

import { DesktopSidebarTiles, OPEN_ROWS_MIN_PX, TILES_FOLLOW_FOCUS_GROUP } from './DesktopSidebarTiles'
import { useProjectsStore } from '@/stores/projects'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { useSidebarStore } from '@/stores/sidebar'

const project = (id: string, pinned: number, tabOrder: number, focusGroupId: string | null = null) => ({
  id, name: id, handle: id, path: `/sample/${id}`, color: '#0f766e', pinned, tabOrder, focusGroupId, iconUrl: null,
  heartbeatEnabled: 0, manuallyActive: 0, workspaces: [{ id: `w-${id}`, projectId: id }],
})
const seed = (n: number, group: (i: number) => string | null = () => null): void => {
  useProjectsStore.setState({
    projects: Array.from({ length: n }, (_, i) => project(`a${i}`, i < 2 ? 1 : 0, i, group(i))),
    activeProjectId: 'a0',
  } as never)
}
const tiles = (root: ParentNode): string[] => Array.from(root.querySelectorAll('[data-desktop-sidebar-grid] [data-sidebar-tile]')).map((t) => t.getAttribute('data-sidebar-tile')!)
const rowIds = (root: ParentNode): string[] => Array.from(root.querySelectorAll('[data-nav-rows] [data-project-id]')).map((r) => r.getAttribute('data-project-id')!)

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null)
  fake.active = []
  useSidebarStore.setState({ isCollapsed: false })
  useFocusGroupsStore.setState({ focusGroupsEnabled: false, activeFocusGroupId: null, focusGroups: [] })
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

describe('guard: the open tiles sidebar\'s focus bar', () => {
  it('nine tiles, then the bar right under them, then the rows in their own scroll area; the footer last', () => {
    seed(13)
    const { container } = render(<DesktopSidebarTiles />)
    expect(tiles(container)).toEqual(['a0', 'a1', 'a2', 'a3', 'a4', 'a5', 'a6', 'a7', 'a8'])
    expect(rowIds(container)).toEqual(['a9', 'a10', 'a11', 'a12'])
    const grid = container.querySelector('[data-desktop-sidebar-grid]')!
    const bar = container.querySelector('[data-dsl-focus-bar]')!
    const scroller = container.querySelector('[data-agents-nav-list]')!
    const gridArea = grid.closest('[data-dsl-grid-scroll]') as HTMLElement
    expect(gridArea.hasAttribute('data-dsl-grid-scroll')).toBe(true)
    expect(gridArea.nextElementSibling).toBe(bar)
    expect(bar.nextElementSibling).toBe(scroller)
    // A short window: the rows keep about two rows' height and the tiles scroll in their own area instead.
    expect(OPEN_ROWS_MIN_PX).toBeGreaterThanOrEqual(80)
    expect((scroller as HTMLElement).style.minHeight).toBe(`${OPEN_ROWS_MIN_PX}px`)
    expect(gridArea.className).toMatch(/\bmin-h-0\b/)
    // It scrolls in its own frame, whose bottom edge fades while more is below.
    const frame = gridArea.querySelector('[data-scroll-edges]') as HTMLElement
    expect(frame).not.toBeNull()
    expect(frame.querySelector('[data-scroll-edges-list]')!.className).toMatch(/\boverflow-y-auto\b/)
    expect(bar.className).toMatch(/\bflex-shrink-0\b/)
    // The tiles and the bar sit outside the rows' scroll area.
    expect(scroller.contains(grid)).toBe(false)
    expect(scroller.contains(bar)).toBe(false)
    expect(scroller.querySelector('[data-nav-rows]')).not.toBeNull()
    expect((scroller as HTMLElement).className).toContain('overflow-y-auto')
    // Groups off: only the palette button, no picker.
    expect(bar.querySelector('[data-testid="focus-picker"]')).toBeNull()
    expect(bar.querySelector('button[aria-label="Command Palette (⌘K)"]')).not.toBeNull()
    // One bar: nothing else carries the picker row; the footer is the root's last row.
    expect(container.querySelectorAll('[data-nav-picker-row]')).toHaveLength(1)
    const root = container.querySelector('[data-desktop-sidebar-tiles]')!
    const footer = container.querySelector('[data-nav-footer]')!
    expect(root.compareDocumentPosition(footer) & Node.DOCUMENT_POSITION_CONTAINED_BY).toBeTruthy()
    expect(bar.compareDocumentPosition(footer) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  })

  it('a group whose agents are all tiles: no rows, so no "more in the tiles above" line', () => {
    seed(9, (i) => (i >= 2 && i % 2 === 0 ? 'g' : 'other'))
    useFocusGroupsStore.setState({ focusGroupsEnabled: true, activeFocusGroupId: 'g', focusGroups: [{ id: 'g', name: 'G', color: null }, { id: 'other', name: 'Other', color: null }] } as never)
    const { container } = render(<DesktopSidebarTiles />)
    expect(rowIds(container)).toEqual([])
    expect(container.querySelector('[data-dsl-group-in-tiles]')).toBeNull()
  })

  it('fewer than nine: the bar follows the last tile row, no rows', () => {
    seed(5)
    const { container } = render(<DesktopSidebarTiles />)
    expect(tiles(container)).toHaveLength(5)
    expect(container.querySelector('[data-dsl-group-in-tiles]')).toBeNull()
    expect(container.querySelector('[data-desktop-sidebar-grid]')!.closest('[data-dsl-grid-scroll]')!.nextElementSibling).toBe(container.querySelector('[data-dsl-focus-bar]'))
    expect(rowIds(container)).toEqual([])
    // No rows: they hold no room.
    expect((container.querySelector('[data-agents-nav-list]') as HTMLElement).style.minHeight).toBe('0px')
  })

  it('a focus group picked: the tiles stay the whole list\'s nine, the group\'s other agents are the rows; the picker is in the bar', () => {
    expect(TILES_FOLLOW_FOCUS_GROUP).toBe(false)
    // a0-a1 pinned; a2..a12; the group "g" holds the odd ones from a3 up, a12 too.
    seed(13, (i) => (i >= 3 && i % 2 === 1) || i === 12 ? 'g' : 'other')
    useFocusGroupsStore.setState({ focusGroupsEnabled: true, activeFocusGroupId: 'g', focusGroups: [{ id: 'g', name: 'G', color: null }, { id: 'other', name: 'Other', color: null }] } as never)
    const { container } = render(<DesktopSidebarTiles />)
    expect(tiles(container)).toEqual(['a0', 'a1', 'a2', 'a3', 'a4', 'a5', 'a6', 'a7', 'a8'])
    expect(rowIds(container)).toEqual(['a9', 'a11', 'a12'])
    expect(container.querySelector('[data-dsl-focus-bar] [data-testid="focus-picker"]')).not.toBeNull()
    // The group's agents among the tiles (a3, a5, a7), said once at the top of its rows.
    expect(container.querySelector('[data-dsl-group-in-tiles]')!.textContent).toBe('3 more among your tiles')
    expect(container.querySelector('[data-dsl-group-in-tiles]')!.nextElementSibling!.hasAttribute('data-nav-rows')).toBe(true)
  })
})
