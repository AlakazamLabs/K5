// @vitest-environment jsdom
// Desktop mode's tiles name their server, as the phone's Home grid does,
// fail loud:
//   - every big tile (the collapsed rail's, the open grid's) shows a pill
//     with the server the server picker shows, over the picture's bottom
//     edge; the rail's small Active tiles don't;
//   - its whole name is its own tip (through tip()), and the tile's
//     accessible name ends ", on <server>";
//   - a long name is cut at the tile's width less a margin, never widening the tile;
//   - a server with no name shows the first part of its host name; with
//     neither, no pill and nothing added to the name;
//   - a status mark moves up clear of the pill, still on the picture's
//     right; the name moves down under it.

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

import { DesktopRailTiles, DesktopSidebarTiles } from './DesktopSidebarTiles'
import { useProjectsStore } from '@/stores/projects'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { useSidebarStore } from '@/stores/sidebar'
import { useHoverTipsStore } from '@/stores/hover-tips'
import { LOCAL_SCOPE_LABEL } from '@/kessel/server-scope'
import { PILL_ABOVE, PILL_BELOW, PILL_HEIGHT, PILL_NAME_GAP, PILL_TILE_MARGIN, pillMarkPlace, pillMaxWidth, pillNameGap, railServerLabel, tileMetrics, railPicture } from '@/lib/desktop-mode/sidebar-tiles'

const HERE = dirname(fileURLToPath(import.meta.url))
const read = (rel: string): string => readFileSync(join(HERE, rel), 'utf8')
const noComments = (s: string): string => s.replace(/\/\*[\s\S]*?\*\//g, ' ').replace(/(^|\s)\/\/.*$/gm, '$1')
const cssRules = (): Array<{ sel: string; body: string }> =>
  noComments(read('desktop-sidebar-tiles.css'))
    .split('}')
    .map((r) => r.split('{'))
    .filter((r) => r.length === 2)
    .map(([s, b]) => ({ sel: s.trim(), body: b }))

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

const host = (label: string, hostname = 'studio.example.k2.dev') => ({ id: 'h1', label, hostname, port: 443, secure: true, token: 'sample-session' })
const seedProjects = (): void => {
  useProjectsStore.setState({
    projects: [project('website-bot', 1, 0), project('build-bot', 0, 1), project('support', 0, 2)],
    activeProjectId: 'website-bot',
  } as unknown as Partial<ReturnType<typeof useProjectsStore.getState>>)
}
const setServer = (active: unknown): void => {
  fake.host = active
  seedProjects()
}
const bigTiles = (root: ParentNode): HTMLElement[] => Array.from(root.querySelectorAll<HTMLElement>('[data-desktop-rail-scroll] [data-sidebar-tile]'))

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null)
  fake.active = [project('support', 0, 3)]
  fake.working = new Set(['build-bot'])
  useHoverTipsStore.setState({ shown: true })
  useSidebarStore.setState({ isCollapsed: true })
  useFocusGroupsStore.setState({ focusGroupsEnabled: false, activeFocusGroupId: null, focusGroups: [] })
  setServer(host('studio'))
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

describe('desktop tiles: the server pill', () => {
  it('guard: every big rail tile shows the picked server in a pill; the small Active tiles do not', () => {
    const { container } = render(<DesktopRailTiles />)
    const tiles = bigTiles(container)
    expect(tiles.length).toBe(3)
    for (const t of tiles) {
      const pill = t.querySelector<HTMLElement>('[data-tile-server]')
      expect(pill, t.getAttribute('data-sidebar-tile') ?? '').not.toBeNull()
      expect(pill!.textContent).toBe('studio')
      expect(pill!.getAttribute('aria-hidden')).toBe('true')
      // Over the picture's bottom edge: inside the picture's box, after it.
      expect(pill!.parentElement?.classList.contains('dsl-pic')).toBe(true)
    }
    const small = container.querySelectorAll('[data-desktop-rail-active] [data-sidebar-tile] [data-tile-server]')
    expect(small.length).toBe(0)
  })

  it('guard: the open grid\'s tiles show it too', () => {
    useSidebarStore.setState({ isCollapsed: false })
    const { container } = render(<DesktopSidebarTiles />)
    const cells = Array.from(container.querySelectorAll<HTMLElement>('[data-dsl-grid-cell] [data-sidebar-tile]'))
    expect(cells.length).toBeGreaterThan(0)
    for (const c of cells) expect(c.querySelector('[data-tile-server]')?.textContent).toBe('studio')
    // Side by side in the grid: each pill stays inside its own tile, less the
    // margin at each side, so it never reaches the tile beside it.
    for (const c of cells) {
      const tileW = Number.parseFloat(c.style.width)
      const max = Number.parseFloat(c.querySelector<HTMLElement>('[data-tile-server]')!.style.maxWidth)
      expect(max).toBe(pillMaxWidth(tileW))
      expect(max + 2 * PILL_TILE_MARGIN).toBeLessThanOrEqual(tileW)
    }
  })

  it('guard: the whole name is the pill\'s own tip (through tip()), and the tile says ", on <server>"', () => {
    const { container } = render(<DesktopRailTiles />)
    const t = container.querySelector<HTMLElement>('[data-desktop-rail-scroll] [data-sidebar-tile="build-bot"]')!
    expect(t.getAttribute('aria-label')).toBe('build-bot, Working, on studio')
    expect(t.querySelector('[data-tile-server]')!.getAttribute('title')).toBe('studio')
    // The tile's own tip stays the agent's.
    expect(t.getAttribute('title')).toBe('build-bot · Working')
    cleanup()
    useHoverTipsStore.setState({ shown: false })
    const off = render(<DesktopRailTiles />).container
    const t2 = off.querySelector<HTMLElement>('[data-desktop-rail-scroll] [data-sidebar-tile="build-bot"]')!
    expect(t2.querySelector('[data-tile-server]')!.hasAttribute('title')).toBe(false)
    expect(t2.getAttribute('aria-label')).toBe('build-bot, Working, on studio')
    expect(read('DesktopSidebarTiles.tsx')).toContain('title={tip(server)}')
  })

  it('guard: a long name is cut at the tile\'s width less a margin, never widening the tile', () => {
    const long = 'build-box-in-the-back-office-rack'
    setServer(host(long))
    const { container } = render(<DesktopRailTiles />)
    const t = bigTiles(container)[0]
    const pill = t.querySelector<HTMLElement>('[data-tile-server]')!
    expect(pill.textContent).toBe(long)
    const colW = Number.parseFloat(t.style.width)
    // Wider than the picture if it needs (the phone's 84px at most), never
    // past the tile less its margin at each side.
    const pic = railPicture(82)
    expect(Number.parseFloat(pill.style.maxWidth)).toBe(pillMaxWidth(colW))
    expect(Number.parseFloat(pill.style.maxWidth)).toBe(colW - 2 * PILL_TILE_MARGIN)
    expect(Number.parseFloat(pill.style.maxWidth)).toBeGreaterThan(pic)
    const chip = cssRules().find((r) => r.sel === '.dsl-root .dsl-chip')!.body
    expect(chip).toMatch(/white-space:\s*nowrap/)
    expect(chip).toMatch(/overflow:\s*hidden/)
    expect(chip).toMatch(/text-overflow:\s*ellipsis/)
    expect(chip).toMatch(/position:\s*absolute/)
    expect(t.getAttribute('aria-label')).toBe(`website-bot, on ${long}`)
  })

  it('guard: no name: the host name\'s first part; neither: no pill and nothing added; this computer: the picker\'s label', () => {
    setServer(host('', 'build-box.example.k2.dev'))
    let c = render(<DesktopRailTiles />).container
    expect(bigTiles(c)[0].querySelector('[data-tile-server]')!.textContent).toBe('build-box')
    cleanup()
    setServer(host('  ', ''))
    c = render(<DesktopRailTiles />).container
    expect(c.querySelectorAll('[data-tile-server]').length).toBe(0)
    expect(bigTiles(c)[0].getAttribute('aria-label')).toBe('website-bot')
    cleanup()
    setServer('local')
    c = render(<DesktopRailTiles />).container
    expect(bigTiles(c)[0].querySelector('[data-tile-server]')!.textContent).toBe(LOCAL_SCOPE_LABEL)
    expect(railServerLabel({ label: '', hostname: '10.20.0.7' }, LOCAL_SCOPE_LABEL)).toBe('10.20.0.7')
    expect(railServerLabel({ label: ' studio ', hostname: 'x.y' }, LOCAL_SCOPE_LABEL)).toBe('studio')
  })

  it('guard: a status mark moves up clear of the pill (still on the right); the name moves down under it', () => {
    const { container } = render(<DesktopRailTiles />)
    const t = container.querySelector<HTMLElement>('[data-desktop-rail-scroll] [data-sidebar-tile="build-bot"]')!
    const m = tileMetrics(railPicture(82))
    const mark = t.querySelector<HTMLElement>('[data-tile-mark]')!
    const place = pillMarkPlace(m.picture)
    expect(Number.parseFloat(mark.style.right)).toBe(place.right)
    expect(Number.parseFloat(mark.style.bottom)).toBe(place.bottom)
    // The phone's place, scaled (12 up, 2 out on 74px), 4px (scaled) over the pill's top.
    expect(place).toEqual({ right: -1.5, bottom: 11 })
    expect(place.bottom).toBeGreaterThan(PILL_ABOVE)
    const name = t.querySelector<HTMLElement>('[data-tile-name]')!
    expect(Number.parseFloat(name.style.marginTop)).toBeGreaterThanOrEqual(PILL_BELOW + PILL_NAME_GAP)
    expect(Number.parseFloat(name.style.marginTop)).toBe(pillNameGap(m.picture))
    // The stylesheet draws the pill where the sizes say.
    const chip = cssRules().find((r) => r.sel === '.dsl-root .dsl-chip')!.body
    expect(chip).toMatch(new RegExp(`bottom:\\s*-${PILL_BELOW}px`))
    expect(chip).toMatch(new RegExp(`height:\\s*${PILL_HEIGHT}px`))
    expect(chip).toMatch(/z-index:\s*3/)
  })

  it('guard: Glass draws the frosted pill (the page at 82%); Terminal a cut chip on the page', () => {
    const rules = cssRules()
    const glass = rules.find((r) => r.sel === 'html[data-style="glass"] .dsl-root .dsl-chip')!.body
    expect(glass).toMatch(/border-radius:\s*var\(--radius-pill\)/)
    expect(glass).toMatch(/backdrop-filter:\s*blur\(var\(--material-blur\)\)/)
    expect(glass).toMatch(/background:\s*color-mix\(in oklab, var\(--dsl-page\) 82%, transparent\)/)
    const term = rules.find((r) => r.sel === 'html[data-style="terminal"] .dsl-root .dsl-chip')!.body
    expect(term).toMatch(/border-radius:\s*0/)
    expect(term).toMatch(/border-color:\s*var\(--color-control-edge\)/)
    expect(read('DesktopSidebarTiles.tsx')).toMatch(/className="dsl-chip" data-tile-server="" data-k2-chamfer="chip"/)
  })
})
