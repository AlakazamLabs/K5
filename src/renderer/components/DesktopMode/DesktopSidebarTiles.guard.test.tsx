// @vitest-environment jsdom
// Desktop mode's sidebar as agent tiles, fail loud:
//   - no :has() or !important in its styles, no <style> per tile;
//   - a tile's right-click opens the row's own menu (agent-row-menu.ts);
//   - a drag reorders with the rows' gesture and writes the canonical
//     order through the projects store, pins among pins;
//   - the open form wires the same menu and drag (its rows and grid cells);
//   - a tile's needs-you ring is the sidebar's own rule and colour;
//   - every rule sits under the tiles' root; the needs-you triangle's
//     backing takes the plate's wash as the discs' rings do;
//   - a name is fitted once per name, weight and width, never splitting a
//     character; the tour's agent anchor is on a tile as on a row; an empty
//     list draws no empty grid.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const menu = vi.hoisted(() => ({ open: vi.fn(async () => {}) }))

// Shared modules keep their real exports; only what the tiles read is faked.
vi.mock('@/components/AgentStatus/useAgentStatus', async (orig) => ({
  ...(await orig<object>()),
  useAgentStatus: () => ({ heartbeat: false, live: null, working: false, status: 'idle', title: '', workingTitle: '' }),
}))
vi.mock('@/stores/unread', async (orig) => ({ ...(await orig<object>()), useWorkspaceThreadUnread: () => null }))
vi.mock('@/lib/room-covered', async (orig) => ({ ...(await orig<object>()), useRoomCovered: () => false }))
vi.mock('@/components/Sidebar/agent-row-menu', () => ({ openAgentRowMenu: menu.open }))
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
}))
vi.mock('@/components/GrokBots/GrokBotRows', async (orig) => ({ ...(await orig<object>()), GrokBotSidebarSection: () => null }))

import { DesktopSidebarTiles } from './DesktopSidebarTiles'
import { useProjectsStore } from '@/stores/projects'
import { useFocusGroupsStore } from '@/stores/focus-groups'

const HERE = dirname(fileURLToPath(import.meta.url))
const read = (rel: string): string => readFileSync(join(HERE, rel), 'utf8')
const noComments = (s: string): string => s.replace(/\/\*[\s\S]*?\*\//g, ' ').replace(/(^|\s)\/\/.*$/gm, '$1')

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

describe('desktop sidebar tiles: styles', () => {
  it('guard: no :has() and no !important in the tiles, no <style> in the tiles', () => {
    expect(noComments(read('desktop-sidebar-tiles.css'))).not.toContain('!important')
    for (const f of ['desktop-sidebar-tiles.css', 'DesktopSidebarTiles.tsx', 'SidebarTile.tsx']) {
      expect(noComments(read(f)), f).not.toContain(':has(')
    }
    expect(noComments(read('DesktopSidebarTiles.tsx'))).not.toMatch(/<style[\s>]/)
  })

  it('guard: every tile rule sits under the root only the mode draws', () => {
    const css = noComments(read('desktop-sidebar-tiles.css'))
    for (const rule of css.split('}')) {
      const sel = rule.split('{')[0].trim()
      // A keyframe step (the working pulse's) is not a selector.
      if (!sel || sel.startsWith('@') || /^(\d+(\.\d+)?%|from|to)$/.test(sel)) continue
      for (const part of sel.split(',')) expect(part, part).toMatch(/\.dsl-root(\s|$)/)
    }
  })

  it("guard: the needs-you triangle's backing takes the plate's wash, as the discs' rings", () => {
    const src = noComments(read('DesktopSidebarTiles.tsx') + read('SidebarTile.tsx') + read('TileMark.tsx'))
    expect(src).toMatch(/<path className="dsl-tri-wash" d=\{TRIANGLE_SOLID\} strokeWidth=\{units\} \/>/)
    const css = noComments(read('desktop-sidebar-tiles.css'))
    const rules = css.split('}').map((r) => r.split('{')).filter((r) => r.length === 2)
    const washed = (state: string, token: string): boolean =>
      rules.some(([sel, body]) => sel.split(',').some((p) => p.includes(state) && p.includes('.dsl-tri-wash')) && body.includes(`fill: var(${token})`) && body.includes(`stroke: var(${token})`))
    expect(washed(':hover', '--dsl-plate-hover')).toBe(true)
    // Selected keeps the hover's fill, so the hover's wash over the backing.
    expect(washed('[aria-current="true"]', '--dsl-plate-hover')).toBe(true)
  })
})

describe('desktop sidebar tiles: keyboard focus on the selected tile', () => {
  const css = noComments(read('desktop-sidebar-tiles.css'))
  const rules = css.split('}').map((r) => r.split('{')).filter((r) => r.length === 2).map(([sel, body]) => ({ sel: sel.trim(), body }))
  const px = (body: string, prop: string): number | null => {
    const m = new RegExp(`(?:^|;|\\s)${prop}:\\s*(-?\\d+(?:\\.\\d+)?)px`).exec(body)
    return m ? Number(m[1]) : null
  }

  it("guard: in Glass the focused selected tile's ring is its own, out from the tile with a gap", () => {
    const ring = rules.filter((r) => r.sel.split(',').some((p) => /html\[data-style="glass"\]/.test(p) && p.includes('.dsl-tile[aria-current="true"]:focus-visible::after')))
    expect(ring).toHaveLength(1)
    const body = ring[0].body
    // The app's ring: 2px in the accent's text strength.
    expect(body).toMatch(/box-shadow:\s*inset 0 0 0 2px var\(--color-accent-text\)/)
    // Moved out from the tile's box (the selected plate is the hover's fill,
    // with no edge), leaving a gap of the page between.
    const out = -(px(body, 'inset') ?? 0)
    expect(rules.find((r) => r.sel === '.dsl-root .dsl-tile[aria-current="true"] > .dsl-plate')?.body ?? '').not.toMatch(/border-color/)
    expect(out - 2).toBeGreaterThanOrEqual(1)
    // ...and never past the rail: the column sits 3.5px in from each side.
    expect(out).toBeLessThanOrEqual(3.5)
    // Concentric with the plate's corner.
    expect(body).toMatch(new RegExp(`border-radius:\\s*calc\\(var\\(--radius-box, 12px\\) \\+ ${out}px\\)`))
  })

  it('guard: Terminal keeps its own frame (no focus rule for it here)', () => {
    expect(rules.filter((r) => r.sel.includes(':focus-visible') && r.sel.includes('terminal'))).toEqual([])
  })
})

describe('desktop sidebar tiles: the row menu and the drag are wired', () => {
  const reorderProjects = vi.fn(async () => {})
  const rect = (top: number, bottom: number, left = 0, right = 87): DOMRect =>
    ({ top, bottom, left, right, width: right - left, height: bottom - top, x: left, y: top, toJSON: () => ({}) }) as DOMRect

  beforeEach(() => {
    reorderProjects.mockClear()
    menu.open.mockClear()
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null)
    // Lay the tiles out as one column: the drag's bounds are tall; each item
    // is 100px down from the one before it in its own list.
    vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
      if (this.hasAttribute('data-agents-nav-list')) return rect(0, 1000)
      const zone = this.getAttribute('data-dsl-zone-item')
      if (zone && this.parentElement) {
        const i = Array.from(this.parentElement.querySelectorAll(`[data-dsl-zone-item="${zone}"]`)).indexOf(this)
        return rect(i * 100, i * 100 + 90)
      }
      return rect(0, 0, 0, 0)
    })
    useFocusGroupsStore.setState({ focusGroupsEnabled: false, activeFocusGroupId: null, focusGroups: [] })
    useProjectsStore.setState({
      projects: [project('a', 1, 0), project('b', 1, 1), project('c', 0, 2), project('d', 0, 3), project('e', 0, 4)],
      activeProjectId: 'a',
      reorderProjects,
    } as unknown as Partial<ReturnType<typeof useProjectsStore.getState>>)
  })
  afterEach(() => {
    cleanup()
    vi.restoreAllMocks()
  })

  const tile = (c: HTMLElement, id: string): HTMLElement => c.querySelector(`[data-sidebar-tile="${id}"]`) as HTMLElement

  it("guard: right-click on a tile opens the row's own menu for that agent", () => {
    const { container } = render(<DesktopSidebarTiles />)
    fireEvent.contextMenu(tile(container, 'c'))
    expect(menu.open).toHaveBeenCalledTimes(1)
    const [, id, opts] = menu.open.mock.calls[0] as unknown as [unknown, string, { onNewWorktree: unknown }]
    expect(id).toBe('c')
    expect(typeof opts.onNewWorktree).toBe('function')
  })

  it('guard: a drag writes the canonical order, the agent moving within its own list', () => {
    const { container } = render(<DesktopSidebarTiles />)
    // c (first of the rest) to the end of the rest.
    fireEvent.mouseDown(tile(container, 'c'), { button: 0, clientX: 40, clientY: 10 })
    fireEvent.mouseMove(document, { clientX: 60, clientY: 280 })
    fireEvent.mouseUp(document, { clientX: 60, clientY: 280 })
    expect(reorderProjects).toHaveBeenLastCalledWith(['a', 'b', 'd', 'e', 'c'])
    // A pin dragged far down stays among the pins.
    fireEvent.mouseDown(tile(container, 'a'), { button: 0, clientX: 40, clientY: 10 })
    fireEvent.mouseMove(document, { clientX: 40, clientY: 900 })
    fireEvent.mouseUp(document, { clientX: 40, clientY: 900 })
    expect(reorderProjects).toHaveBeenLastCalledWith(['b', 'a', 'c', 'd', 'e'])
  })

  it('guard: the tiles keep the order: pins, then the rest', () => {
    const { container } = render(<DesktopSidebarTiles />)
    const ids = Array.from(container.querySelectorAll('[data-sidebar-tile]')).map((n) => n.getAttribute('data-sidebar-tile'))
    expect(ids).toEqual(['a', 'b', 'c', 'd', 'e'])
  })

  it('guard: the open form wires the same menu and drag on its grid cells and rows', () => {
    const src = noComments(read('DesktopSidebarTiles.tsx') + read('SidebarTile.tsx'))
    expect(src).toContain('openAgentRowMenu(')
    expect(src).toContain('onContextMenu={(e) => onContextMenu(e, project.id)}')
    expect(src).toContain('<SingleProjectItem project={project} isActive={selected} onContextMenu={onContextMenu} />')
    expect(src.match(/useRowDragReorder<Zone>\(\)/g)).toHaveLength(1)
    expect(src).toContain('reorderedZoneIds(allIds, zonesRef.current[zone], projectId, gap)')
    expect(src).toContain('gapAt: (container, x, y) => readingOrderGap(zoneBoxes(container, zone), x, y)')
    expect(src.match(/\{\.\.\.dragProps\(zone, p\)\}/g)?.length).toBe(1)
    expect(src).toContain('dragProps={dragProps(zone, p)}')
    // One menu: no copy of its items here.
    expect(src).not.toContain('renameAgentMenuItem(')
  })

  it("guard: a tile that needs you shows the triangle, no ring; the sidebar's own rule and colour", () => {
    const src = noComments(read('DesktopSidebarTiles.tsx') + read('SidebarTile.tsx'))
    expect(src).not.toContain('<NeedsYouRing')
    expect(src).not.toContain('dsl-ny-ring')
    // A terminal's alone: cards waiting on you never light it (the mark is the view's).
    expect(src).toContain('const mark = tileMark(view)')
    expect(src).not.toContain('needsYou=')
    expect(src).not.toMatch(/status === 'needs-you'/)
    const css = noComments(read('desktop-sidebar-tiles.css'))
    expect(css).toMatch(/--dsl-ny:\s*var\(--ny-edge/)
    // No second ring on the rows (they wear the sidebar's, data-needs-you).
    expect(css).not.toContain('data-agent-row-avatar')
    expect(css).not.toContain('[data-nav-agent-row] > :first-child')
  })
})

describe('desktop sidebar tiles: names, the tour anchor and the empty list', () => {
  const lone = /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/

  beforeEach(() => {
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null)
    useFocusGroupsStore.setState({ focusGroupsEnabled: false, activeFocusGroupId: null, focusGroups: [] })
    useProjectsStore.setState({
      projects: [project('a', 1, 0), project('b', 1, 1), project('c', 0, 2), project('d', 0, 3), project('e', 0, 4)],
      activeProjectId: 'a',
    } as unknown as Partial<ReturnType<typeof useProjectsStore.getState>>)
  })
  afterEach(() => {
    cleanup()
    vi.restoreAllMocks()
  })

  it('guard: a cut name never splits an emoji', () => {
    useProjectsStore.setState({
      projects: [{ ...project('a', 0, 0), name: '\u{1F680}'.repeat(12) }, { ...project('b', 0, 1), name: 'x\u{1F98A}'.repeat(9) }],
    } as unknown as Partial<ReturnType<typeof useProjectsStore.getState>>)
    const { container } = render(<DesktopSidebarTiles />)
    const names = Array.from(container.querySelectorAll('[data-tile-name]')).map((n) => n.textContent ?? '')
    expect(names).toHaveLength(2)
    for (const n of names) {
      expect(n, n).toContain('\u2026')
      expect(lone.test(n), n).toBe(false)
    }
  })

  it("guard: a tile's name is fitted once, not on every render (no style read per render)", () => {
    const r = render(<DesktopSidebarTiles />)
    const spy = vi.spyOn(window, 'getComputedStyle')
    r.rerender(<DesktopSidebarTiles />)
    r.rerender(<DesktopSidebarTiles />)
    expect(spy.mock.calls.filter(([el]) => el === document.body)).toHaveLength(0)
  })

  it("guard: the tour's agent anchor is on one tile, the first shown, as on today's rows", () => {
    const { container } = render(<DesktopSidebarTiles />)
    const anchors = container.querySelectorAll('[data-tour="sidebar-agent"]')
    expect(anchors).toHaveLength(1)
    expect(anchors[0].getAttribute('data-project-id')).toBe('a')
  })

  it('guard: the open form draws no empty grid above the empty state', () => {
    useProjectsStore.setState({ projects: [] } as unknown as Partial<ReturnType<typeof useProjectsStore.getState>>)
    const { container, getByText } = render(<DesktopSidebarTiles />)
    expect(getByText('No workspaces yet')).toBeTruthy()
    expect(container.querySelector('[data-desktop-sidebar-grid]')).toBeNull()
  })
})
