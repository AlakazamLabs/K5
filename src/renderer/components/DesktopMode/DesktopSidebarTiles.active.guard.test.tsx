// @vitest-environment jsdom
// Desktop mode's sidebar: the Active zone reads as the kept set, fail loud.
//   - the collapsed rail's Active zone sits under a rule with a small
//     "Active" label (the nav's section label), before its tiles;
//   - each of its tiles says "Active · <name>" in its tip and its accessible
//     name; the big tiles above never do;
//   - in the open form, the Active drawer's shortcut hint and row numbers
//     take the small-label size, scoped to Desktop mode; with the mode off
//     the shared hint and number column keep their sizes.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const active = vi.hoisted(() => ({ list: [] as unknown[] }))

vi.mock('@/components/AgentStatus/useAgentStatus', async (orig) => ({
  ...(await orig<object>()),
  useAgentStatus: () => ({ heartbeat: false, live: null, working: false, status: 'idle', title: '', workingTitle: '' }),
}))
vi.mock('@/stores/unread', async (orig) => ({ ...(await orig<object>()), useWorkspaceThreadUnread: () => null }))
vi.mock('@/lib/room-covered', async (orig) => ({ ...(await orig<object>()), useRoomCovered: () => false }))
vi.mock('@/components/Sidebar/agent-row-menu', () => ({ openAgentRowMenu: vi.fn(async () => {}) }))
vi.mock('@/components/Sidebar/ActiveBar', async (orig) => ({ ...(await orig<object>()), default: () => null, useActiveBarItems: () => active.list }))
vi.mock('@/components/Sidebar/ProjectAvatar', async (orig) => ({
  ...(await orig<object>()),
  default: ({ projectName }: { projectName: string }) => <span data-k2-avatar="">{projectName.charAt(0)}</span>,
}))
vi.mock('@/components/Sidebar/ResizeHandle', () => ({ default: () => null }))
vi.mock('@/components/Sidebar/WorktreeDialog', () => ({ default: () => null }))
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

import { DesktopRailTiles } from './DesktopSidebarTiles'
import { ShortcutRangeHint } from '@/components/Sidebar/ShortcutRangeHint'
import { NumberColumn } from '@/components/AgentStatus/AgentStatusCluster'
import { useProjectsStore } from '@/stores/projects'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { useSidebarStore } from '@/stores/sidebar'
import { useHoverTipsStore } from '@/stores/hover-tips'

const HERE = dirname(fileURLToPath(import.meta.url))
const read = (rel: string): string => readFileSync(join(HERE, rel), 'utf8')
const noComments = (s: string): string => s.replace(/\/\*[\s\S]*?\*\//g, ' ').replace(/(^|\s)\/\/.*$/gm, '$1')
const tilesCss = (): Array<[string, string]> =>
  noComments(read('desktop-sidebar-tiles.css'))
    .split('}')
    .map((r) => r.split('{'))
    .filter((r): r is [string, string] => r.length === 2)
    .map(([s, b]) => [s.trim(), b])

const project = (id: string, pinned: number, tabOrder: number) => ({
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
  workspaces: [{ id: `w-${id}`, projectId: id }],
})

beforeEach(() => {
  // Names measure 7px a character (no canvas in jsdom).
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null)
  active.list = [project('docs', 0, 1), project('support', 0, 6)]
  useHoverTipsStore.setState({ shown: true })
  useSidebarStore.setState({ isCollapsed: true })
  useFocusGroupsStore.setState({ focusGroupsEnabled: false, activeFocusGroupId: null, focusGroups: [] })
  useProjectsStore.setState({
    projects: [project('alpha', 1, 0), project('docs', 0, 1), project('charlie', 0, 2)],
    activeProjectId: 'docs',
  } as unknown as Partial<ReturnType<typeof useProjectsStore.getState>>)
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

describe('desktop sidebar: the collapsed Active zone names itself', () => {
  it('guard: the rail\'s Active zone sits under a rule with a small "Active" label before its tiles', () => {
    const { container } = render(<DesktopRailTiles />)
    const zone = container.querySelector<HTMLElement>('[data-desktop-rail-active]')!
    expect(zone).not.toBeNull()
    expect(zone.className).toMatch(/(^|\s)border-t(\s|$)/)
    const label = zone.querySelector<HTMLElement>('[data-dsl-active-label]')
    expect(label, 'a visible label in the zone').not.toBeNull()
    // The nav's own section label (its small-label size and muted ink).
    const word = label!.querySelector<HTMLElement>('[data-nav-section-label]')
    expect(word?.textContent).toBe('Active')
    // The group already says "Active" to a screen reader: the label is not read twice.
    expect(label!.getAttribute('aria-hidden')).toBe('true')
    // Above the first tile, in the same column.
    const first = zone.querySelector<HTMLElement>('[data-sidebar-tile]')!
    expect(label!.compareDocumentPosition(first) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(label!.parentElement).toBe(first.parentElement)
  })

  it('guard: an Active tile says "Active · <name>" in its tip and its accessible name; the big tiles do not', () => {
    const { container } = render(<DesktopRailTiles />)
    const zone = container.querySelector<HTMLElement>('[data-desktop-rail-active]')!
    const docs = zone.querySelector<HTMLElement>('[data-sidebar-tile="docs"]')!
    expect(docs.getAttribute('title')).toBe('Active · docs')
    expect(docs.getAttribute('aria-label')).toMatch(/^Active · docs(,|$)/)
    const support = zone.querySelector<HTMLElement>('[data-sidebar-tile="support"]')!
    expect(support.getAttribute('aria-label')).toMatch(/^Active · support(,|$)/)
    const big = container.querySelector<HTMLElement>('[data-desktop-rail-scroll] [data-sidebar-tile="docs"]')!
    expect(big.getAttribute('aria-label')).toMatch(/^docs(,|$)/)
    expect(big.getAttribute('title')).toBe('docs')
  })

  it('guard: with tips off, an Active tile keeps "Active · <name>" in its accessible name', () => {
    useHoverTipsStore.setState({ shown: false })
    const { container } = render(<DesktopRailTiles />)
    const docs = container.querySelector<HTMLElement>('[data-desktop-rail-active] [data-sidebar-tile="docs"]')!
    expect(docs.getAttribute('aria-label')).toMatch(/^Active · docs(,|$)/)
  })
})

describe("desktop sidebar: the open Active drawer's hint and numbers", () => {
  const ruleFor = (part: string): string | undefined =>
    tilesCss().find(([s]) => s.split(',').some((one) => one.includes('.dsl-root') && one.includes('[data-active-bar]') && one.includes(part)))?.[1]

  it("guard: in Desktop mode the ⌘ 1-9 hint and the row numbers take the small-label size, colours untouched", () => {
    for (const part of ['[data-shortcut-hint]', '[data-slot="number"]']) {
      const body = ruleFor(part)
      expect(body, part).toBeDefined()
      expect(body!.replace(/\s+/g, ' '), part).toMatch(/font-size: var\(--type-sm\)/)
      // The size only: the ink (and its contrast) stays the shared one.
      expect(body!, part).not.toMatch(/(^|[;\s])color\s*:/)
    }
  })

  it('guard: the drawer these rules reach is drawn inside the tiles\' root (Desktop mode only)', () => {
    const src = noComments(read('DesktopSidebarTiles.tsx'))
    const root = src.indexOf('data-desktop-sidebar-tiles=""')
    expect(root).toBeGreaterThan(-1)
    expect(src.lastIndexOf('className="dsl-root', root)).toBeGreaterThan(-1)
    expect(src.indexOf('<ActiveBar', root)).toBeGreaterThan(root)
  })

  it('guard: with the mode off, the shared hint and number column keep their sizes', () => {
    const { container } = render(
      <div>
        <ShortcutRangeHint combo="⌘ 1-9" />
        <NumberColumn index={0} />
      </div>,
    )
    expect(container.querySelector('[data-shortcut-hint]')!.className).toMatch(/(^|\s)text-\[9px\](\s|$)/)
    expect(container.querySelector('[data-slot="number"]')!.className).toMatch(/(^|\s)text-\[10px\](\s|$)/)
  })
})
