// @vitest-environment jsdom
// Desktop mode's sidebar and retired agents, fail loud:
//   - a retired agent is never a tile (collapsed rail or open grid and rows);
//   - the open sidebar draws the nav's own Retired section (RetiredAgents,
//     folded), with the retired agent in it once unfolded;
//   - its right-click is the row's menu, which offers Bring Back… for a
//     retired agent and opens the retire dialog for it.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render } from '@testing-library/react'

const menu = vi.hoisted(() => ({ shown: [] as { id: string; label: string }[][], pick: null as string | null }))

vi.mock('@/lib/context-menu', async (orig) => ({
  ...(await orig<object>()),
  showContextMenu: vi.fn(async (items: { id: string; label: string }[]) => {
    menu.shown.push(items)
    return menu.pick
  }),
}))
vi.mock('@/components/RetireAgentDialog/retire-rights', async (orig) => ({ ...(await orig<object>()), canRetireNow: async () => true }))
vi.mock('@/lib/installed-editors', async (orig) => ({ ...(await orig<object>()), installedEditorsDefaultFirst: async () => [] }))
vi.mock('@/lib/clone-permissions', async (orig) => ({
  ...(await orig<object>()),
  fetchClonePerms: async () => null,
  pullAllowed: () => false,
  pushAllowed: () => false,
}))
vi.mock('@/components/AgentStatus/useAgentStatus', async (orig) => ({
  ...(await orig<object>()),
  useAgentStatus: () => ({ heartbeat: false, live: null, working: false, status: 'idle', title: '', workingTitle: '' }),
}))
vi.mock('@/stores/unread', async (orig) => ({ ...(await orig<object>()), useWorkspaceThreadUnread: () => null }))
vi.mock('@/lib/room-covered', async (orig) => ({ ...(await orig<object>()), useRoomCovered: () => false }))
vi.mock('@/components/Sidebar/ActiveBar', async (orig) => ({ ...(await orig<object>()), default: () => null, useActiveBarItems: () => [] }))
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
vi.mock('@/components/SetupChecklist/SetupChecklist', async (orig) => ({
  ...(await orig<object>()),
  SetupChecklist: () => null,
  SetupChecklistRailButton: () => null,
}))
vi.mock('@/components/GrokBots/GrokBotRows', async (orig) => ({ ...(await orig<object>()), GrokBotSidebarSection: () => <div data-testid="grok-bots" /> }))

import { DesktopRailTiles, DesktopSidebarTiles } from './DesktopSidebarTiles'
import { useProjectsStore } from '@/stores/projects'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { useRetireAgentDialogStore } from '@/stores/retire-agent-dialog'
import { RETIRE_AGENT_MENU_ID, RETIRED_AGENT_LABEL } from '@/lib/agent-retire'

const project = (id: string, pinned: number, tabOrder: number, retired: { at: number; note: string; successor: string } | null = null) => ({
  id,
  name: id,
  handle: id,
  path: `/sample/${id}`,
  color: '#0f766e',
  pinned,
  tabOrder,
  focusGroupId: null,
  iconUrl: null,
  heartbeatEnabled: 0,
  manuallyActive: 0,
  retired,
  workspaces: [{ id: `w-${id}`, projectId: id }],
})

const GONE = { at: Date.UTC(2026, 11, 18), note: '', successor: '' }

describe('desktop sidebar tiles: a retired agent', () => {
  beforeEach(() => {
    menu.shown = []
    menu.pick = null
    localStorage.clear()
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null)
    useFocusGroupsStore.setState({ focusGroupsEnabled: false, activeFocusGroupId: null, focusGroups: [] })
    useProjectsStore.setState({
      // One retired among the pins, one among the rest.
      projects: [project('a', 1, 0), project('old-pin', 1, 1, GONE), project('c', 0, 2), project('gone', 0, 3, GONE)],
      activeProjectId: 'a',
    } as unknown as Partial<ReturnType<typeof useProjectsStore.getState>>)
  })
  afterEach(() => {
    cleanup()
    vi.restoreAllMocks()
  })

  it('guard: is never a tile, on the collapsed rail or in the open grid and rows', () => {
    const rail = render(<DesktopRailTiles />)
    const railIds = Array.from(rail.container.querySelectorAll('[data-sidebar-tile]')).map((n) => n.getAttribute('data-sidebar-tile'))
    expect(railIds).toEqual(['a', 'c'])
    // The collapsed rail has no Retired section, as today's rail has none.
    expect(rail.container.querySelector('[data-nav-section="retired"]')).toBeNull()
    rail.unmount()
    const open = render(<DesktopSidebarTiles />)
    const shown = [
      ...Array.from(open.container.querySelectorAll('[data-sidebar-tile]')).map((n) => n.getAttribute('data-sidebar-tile')),
      ...Array.from(open.container.querySelectorAll('[data-agent-row]')).map((n) => n.getAttribute('data-testid')?.replace('row-', '')),
    ]
    expect(shown).toContain('a')
    expect(shown).toContain('c')
    expect(shown).not.toContain('gone')
    expect(shown).not.toContain('old-pin')
  })

  it('guard: the open sidebar draws the Retired section, folded, before the Grok Bots; unfolded it lists the retired agents', () => {
    const { container, getByTestId } = render(<DesktopSidebarTiles />)
    const section = container.querySelector('[data-nav-section="retired"]') as HTMLElement
    expect(section).toBeTruthy()
    expect(section.textContent).toContain('Retired')
    expect(section.querySelector('[data-testid="retired-count"]')?.textContent).toContain('2')
    // Folded by default; after the agents, right before the Grok Bots.
    expect(section.querySelector('[data-retired-agent]')).toBeNull()
    expect(section.compareDocumentPosition(getByTestId('grok-bots')) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    fireEvent.click(section.querySelector('button[aria-expanded]') as HTMLElement)
    const ids = Array.from(section.querySelectorAll('[data-retired-agent]')).map((n) => n.getAttribute('data-retired-agent'))
    expect(ids.sort()).toEqual(['gone', 'old-pin'])
  })

  it("guard: a retired agent's right-click is the row's menu, with Bring Back…, which opens the retire dialog for it", async () => {
    const opened = vi.spyOn(useRetireAgentDialogStore.getState(), 'open')
    menu.pick = RETIRE_AGENT_MENU_ID
    const { container } = render(<DesktopSidebarTiles />)
    fireEvent.click(container.querySelector('[data-nav-section="retired"] button[aria-expanded]') as HTMLElement)
    const row = container.querySelector('[data-retired-agent="gone"]') as HTMLElement
    await act(async () => {
      fireEvent.contextMenu(row)
      for (let i = 0; i < 10 && menu.shown.length === 0; i++) await new Promise((r) => setTimeout(r, 0))
      await new Promise((r) => setTimeout(r, 0))
    })
    expect(menu.shown).toHaveLength(1)
    expect(menu.shown[0].map((i) => i.label)).toContain(RETIRED_AGENT_LABEL)
    expect(RETIRED_AGENT_LABEL).toBe('Bring Back…')
    expect(opened).toHaveBeenCalledWith('gone')
  })
})
