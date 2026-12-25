// @vitest-environment jsdom
// guard: Home's agents as tiles (HomeTiles.tsx), fail loud:
//   - the open sidebar: the group's first nine entries in Home's order (pins
//     first) as tiles, the rest as rows; tiles carry no pin mark;
//   - the collapsed rail: every entry a tile, the pins first under the rule;
//   - another server's agent always wears its server's pill; this server's
//     agents only while several servers are in play;
//   - a person or a channel is a tile with no status mark and no needs-you
//     ring;
//   - Home with tiles off draws no tile at all (today's rows and icons).

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { readFileSync } from 'node:fs'

const HERE = dirname(fileURLToPath(import.meta.url))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/components/AgentStatus/useAgentStatus', async (orig) => ({
  ...(await orig<object>()),
  useAgentStatus: () => ({ heartbeat: false, live: null, working: false, status: 'needs-you', title: 'Needs you', workingTitle: '' }),
}))
vi.mock('@/stores/unread', async (orig) => ({ ...(await orig<object>()), useWorkspaceThreadUnread: () => null }))
vi.mock('@/components/Sidebar/ProjectAvatar', async (orig) => ({
  ...(await orig<object>()),
  default: ({ projectName }: { projectName: string }) => <span data-k2-avatar="">{projectName.charAt(0)}</span>,
}))
const remote = vi.hoisted(() => ({
  view: { heartbeat: false, live: true, working: true, status: 'idle', title: '', workingTitle: 'Working' } as Record<string, unknown>,
  badges: { unread: 2, waiting: 0, muted: false, tickets: 0, ticketsMine: 0 } as Record<string, unknown>,
}))
vi.mock('./other-row-facts', () => ({
  useOtherRowFacts: (row: { label: string }) => ({
    status: { kind: 'live', label: 'Live', people: [] },
    place: 'Harbor',
    onConnected: false,
    isActive: false,
    view: remote.view,
    badges: remote.badges,
    reach: 'live',
    canOpen: true,
    title: `Open ${row.label} from Harbor here`,
    avatarUrl: null,
    peopleScope: null,
    color: '#888888',
  }),
}))

import { HomeRailTiles, HomeTileGrid, homeTileCount, showHereChip } from './HomeTiles'
import { useHomesStore, type Home, type HomeRow } from '@/stores/homes'
import { useProjectsStore } from '@/stores/projects'
import { useConnectHostStore } from '@/stores/connect-host'
import { activeHomeHostKey } from '@/lib/home-address'

afterEach(() => cleanup())

function setup(extraRemote: boolean): { home: Home; rows: HomeRow[] } {
  const here = activeHomeHostKey(useConnectHostStore.getState().activeHost)
  useConnectHostStore.setState({ connectionStatus: 'connected' } as never)
  const names = ['a1', 'a2', 'a3', 'a4', 'a5', 'a6', 'a7', 'a8', 'a9', 'a10', 'a11']
  useProjectsStore.setState({
    projects: names.map((n, i) => ({ id: `p-${n}`, name: n, path: `/w/${n}`, color: '#123456', pinned: 0, tabOrder: i, workspaces: [{ id: `w-${n}` }] })) as never,
  })
  const rows: HomeRow[] = names.map((n) => ({ address: `${n}::${here}`, workspaceId: `p-${n}`, label: n }))
  // a10 pinned: pins first, so it is a tile; a11 past the nine is a row.
  rows[9] = { ...rows[9], pinOrder: 'a0' }
  if (extraRemote) rows.splice(3, 0, { address: 'ledger::harbor.example', workspaceId: 'r-ledger', label: 'ledger' })
  rows.splice(4, 0, { kind: 'person', address: `k2:connect:maya::${here}`, workspaceId: null, label: 'Maya' })
  const home: Home = { id: 'g', name: 'Studio', rows }
  useHomesStore.setState({ homes: [home], selectedId: 'g' } as never)
  return { home, rows }
}

describe('guard: Home tiles', () => {
  it('the first nine entries, pins first, are tiles; tiles carry no pin mark', async () => {
    const { home } = setup(true)
    const { displayRows } = await import('@/lib/home-row-order')
    const shown = displayRows(home)
    expect(shown[0].label).toBe('a10')
    const { container } = render(<HomeTileGrid home={home} rows={shown} />)
    const tiles = Array.from(container.querySelectorAll('[data-home-tile]')).map((t) => t.getAttribute('data-home-tile'))
    expect(tiles).toHaveLength(homeTileCount(shown))
    expect(tiles).toHaveLength(9)
    expect(tiles).toEqual(shown.slice(0, 9).map((r) => r.address))
    expect(container.querySelector('[data-home-row-pin]')).toBeNull()
  })

  it('another server always says its server; this server only when several are in play', () => {
    const { home, rows } = setup(true)
    const { container } = render(<HomeTileGrid home={home} rows={rows} />)
    const remote = container.querySelector('[data-home-tile="ledger::harbor.example"]')!
    expect(remote.querySelector('[data-tile-server]')?.textContent).toBe('Harbor')
    expect(remote.getAttribute('aria-label')).toMatch(/on Harbor$/)
    // Two servers among the rows: this server's agents wear its pill too.
    const here = container.querySelector('[data-home-tile^="a1::"]')!
    expect(here.querySelector('[data-tile-server]')).not.toBeNull()
    expect(showHereChip(new Set(['local']), 0)).toBe(false)
    expect(showHereChip(new Set(['local']), 1)).toBe(false)
    expect(showHereChip(new Set(['local', 'harbor.example']), 0)).toBe(true)
    expect(showHereChip(new Set(['local']), 2)).toBe(true)
  })

  it('one server only: no pills on this server\'s agents', () => {
    const { home, rows } = setup(false)
    useConnectHostStore.setState({ hosts: [] } as never)
    const { container } = render(<HomeTileGrid home={home} rows={rows} />)
    expect(container.querySelectorAll('[data-home-tile] [data-tile-server]')).toHaveLength(0)
  })

  it('a person is a tile with no status mark and no needs-you ring', () => {
    const { home, rows } = setup(true)
    const { container } = render(<HomeTileGrid home={home} rows={rows} />)
    const person = container.querySelector('[data-home-tile-chat="person"]')!
    expect(person).not.toBeNull()
    expect(person.querySelector('[data-tile-mark]')).toBeNull()
    expect(person.querySelector('.dsl-ny-ring')).toBeNull()
    // The agents beside it keep theirs (needs you: the mark and the ring).
    const agent = container.querySelector('[data-home-tile^="a1::"]')!
    expect(agent.querySelector('[data-tile-mark="needs-you"]')).not.toBeNull()
    expect(agent.querySelector('.dsl-ny-ring')).not.toBeNull()
  })

  it('the rail draws every entry as a tile, the pins first under the rule', async () => {
    const { home } = setup(true)
    const { displayRows } = await import('@/lib/home-row-order')
    const shown = displayRows(home)
    const { container } = render(<HomeRailTiles home={home} rows={shown} />)
    expect(container.querySelectorAll('[data-home-tile]')).toHaveLength(shown.length)
    const kids = Array.from(container.querySelector('[data-home-rail-tiles]')!.children)
    expect(kids[1].hasAttribute('data-home-rail-pin-rule')).toBe(true)
  })
})

const cssBody = async (sel: string): Promise<string> => {
  const { readFileSync } = await import('node:fs')
  const css = readFileSync(join(HERE, '../DesktopMode/desktop-sidebar-tiles.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, ' ')
  const at = css.indexOf(`${sel} {`)
  expect(at, sel).toBeGreaterThan(-1)
  return css.slice(at, css.indexOf('}', at))
}

describe('guard: another server\'s agent that needs you', () => {
  it('open: the needs-you mark, the steady ring and its unread dot, as the Server view\'s tiles', async () => {
    remote.view = { heartbeat: false, live: true, working: false, status: 'needs-you', title: 'Needs you', workingTitle: '' }
    remote.badges = { unread: 1, waiting: 0, muted: false, tickets: 0, ticketsMine: 0 }
    const { home } = setup(true)
    const { displayRows } = await import('@/lib/home-row-order')
    const { container } = render(<HomeTileGrid home={home} rows={displayRows(home)} />)
    const tile = container.querySelector('[data-home-tile="ledger::harbor.example"]')!
    expect(tile.querySelector('[data-tile-mark="needs-you"]')).not.toBeNull()
    expect(tile.querySelector('.dsl-ny-ring')).not.toBeNull()
    expect(tile.querySelector('[data-tile-unread="unread"]')).not.toBeNull()
    expect(container.querySelector('[data-home-tiles]')!.hasAttribute('data-tiles-rail')).toBe(false)
  })

  it('collapsed: no orange (the rail\'s one rule hides the mark and the ring), the words still in its name', async () => {
    remote.view = { heartbeat: false, live: true, working: false, status: 'needs-you', title: 'Needs you', workingTitle: '' }
    remote.badges = { unread: 1, waiting: 2, muted: false, tickets: 0, ticketsMine: 0 }
    const { home } = setup(true)
    const { displayRows } = await import('@/lib/home-row-order')
    const { container } = render(<HomeRailTiles home={home} rows={displayRows(home)} />)
    expect(container.querySelector('[data-home-rail-tiles]')!.hasAttribute('data-tiles-rail')).toBe(true)
    const tile = container.querySelector('[data-home-tile="ledger::harbor.example"]')!
    expect(tile.querySelector('[data-tile-count]')).toBeNull()
    expect(tile.querySelector('[data-tile-unread="unread"]')).not.toBeNull()
    const name = tile.getAttribute('aria-label')!
    expect(name).toContain('Needs you')
    expect(name).toContain('1 unread')
    expect(name).toContain('2 waiting on you')
    expect(await cssBody('[data-tiles-rail].dsl-root')).toMatch(/--dsl-ny-ring:\s*none;\s*--dsl-ny-mark:\s*none/)
    expect(await cssBody('.dsl-root .dsl-mark[data-tile-mark="needs-you"]')).toMatch(/display:\s*var\(--dsl-ny-mark, block\)/)
    expect(await cssBody('.dsl-root .dsl-ny-ring')).toMatch(/display:\s*var\(--dsl-ny-ring\)/)
    // Both rails carry it.
    const { readFileSync } = await import('node:fs')
    const desk = readFileSync(join(HERE, '../DesktopMode/DesktopSidebarTiles.tsx'), 'utf8')
    expect(desk).toMatch(/data-desktop-rail-tiles=""\s+data-tiles-rail=""/)
  })
})

describe('guard: the open tile\'s counts', () => {
  it('any number unread is the plain dot; cards waiting draw nothing more; the words in full', () => {
    remote.view = { heartbeat: false, live: true, working: false, status: 'idle', title: '', workingTitle: '' }
    remote.badges = { unread: 7, waiting: 0, muted: false, tickets: 0, ticketsMine: 0 }
    const { home, rows } = setup(true)
    let r = render(<HomeTileGrid home={home} rows={rows} />)
    let tile = r.container.querySelector('[data-home-tile="ledger::harbor.example"]')!
    expect(tile.querySelector('[data-tile-count]')).toBeNull()
    expect(tile.querySelector('.dsl-dot[data-tile-unread="unread"]')).not.toBeNull()
    expect(tile.getAttribute('aria-label')).toContain('7 unread')
    r.unmount()
    remote.badges = { unread: 7, waiting: 0, muted: true, tickets: 0, ticketsMine: 0 }
    r = render(<HomeTileGrid home={home} rows={rows} />)
    tile = r.container.querySelector('[data-home-tile="ledger::harbor.example"]')!
    expect(tile.querySelector('.dsl-dot[data-tile-unread="muted"]')).not.toBeNull()
    r.unmount()
    // Cards waiting: no orange and no figures on the tile; the dot when unread; the words in its name.
    remote.badges = { unread: 3, waiting: 2, muted: false, tickets: 0, ticketsMine: 0 }
    r = render(<HomeTileGrid home={home} rows={rows} />)
    tile = r.container.querySelector('[data-home-tile="ledger::harbor.example"]')!
    expect(tile.querySelector('[data-tile-count]')).toBeNull()
    expect(tile.querySelector('.dsl-count')).toBeNull()
    expect(tile.querySelector('.dsl-dot[data-tile-unread="unread"]')).not.toBeNull()
    expect(tile.textContent).not.toMatch(/\d/)
    expect(tile.getAttribute('aria-label')).toContain('3 unread')
    expect(tile.getAttribute('aria-label')).toContain('2 waiting on you')
    r.unmount()
    remote.badges = { unread: 2, waiting: 0, muted: false, tickets: 0, ticketsMine: 0 }
    remote.view = { heartbeat: false, live: true, working: true, status: 'idle', title: '', workingTitle: 'Working' }
  })

  it('no count pill is styled at all', async () => {
    const { readFileSync } = await import('node:fs')
    const css = readFileSync(join(HERE, '../DesktopMode/desktop-sidebar-tiles.css'), 'utf8')
    expect(css).not.toContain('.dsl-count')
  })
})

describe('guard: tiles a tiny bit larger, and the rail\'s one top row', () => {
  it('the open sidebar\'s default width grows by TILE_OPEN_EXTRA_PX while it draws tiles, as a real default; a drag starts from what is drawn and never jumps', async () => {
    const { TILE_OPEN_EXTRA_PX } = await import('@/lib/desktop-mode/sidebar-tiles')
    expect(TILE_OPEN_EXTRA_PX).toBe(8)
    const { useSidebarStore, chosenOrDefaultWidth } = await import('@/stores/sidebar')
    const { useSidebarTilesExtraStore } = await import('@/stores/sidebar-tiles-extra')
    const { SIDEBAR_DEFAULT_WIDTH } = await import('../../../shared/constants')
    useSidebarStore.setState({ width: SIDEBAR_DEFAULT_WIDTH, widthChosen: false })
    useSidebarTilesExtraStore.getState().set(TILE_OPEN_EXTRA_PX)
    const drawn = (): number => chosenOrDefaultWidth(useSidebarStore.getState(), useSidebarTilesExtraStore.getState().px)
    expect(drawn()).toBe(SIDEBAR_DEFAULT_WIDTH + 8)
    // A drag passing exactly the list's default stays there (no jump to +8).
    useSidebarStore.getState().setWidth(SIDEBAR_DEFAULT_WIDTH)
    expect(drawn()).toBe(SIDEBAR_DEFAULT_WIDTH)
    // The edge's double-click: the tiles' default again.
    useSidebarStore.getState().resetWidth()
    expect(drawn()).toBe(SIDEBAR_DEFAULT_WIDTH + 8)
    // Tiles off: the list's default.
    useSidebarTilesExtraStore.getState().set(0)
    expect(drawn()).toBe(SIDEBAR_DEFAULT_WIDTH)
    // The drag starts from that same number, never a measured box (Terminal's 1px edge).
    const { readFileSync } = await import('node:fs')
    const handle = readFileSync(join(HERE, '../Sidebar/ResizeHandle.tsx'), 'utf8')
    expect(handle).toContain('const startWidth = displayedSidebarWidth(chosenOrDefaultWidth(useSidebarStore.getState(), useSidebarTilesExtraStore.getState().px), isSetupChecklistShowing())')
    expect(handle).not.toContain('getBoundingClientRect')
    const layout = readFileSync(join(HERE, '../Layout/Layout.tsx'), 'utf8')
    expect(layout).toContain('const tilesExtra = tiles || homeTiles ? TILE_OPEN_EXTRA_PX : 0')
    expect(readFileSync(join(HERE, '../Layout/AgentsShell.tsx'), 'utf8')).toContain('homeTiles={onHome && homeTiles}')
  })

  it('the tiles rail\'s top is one row: … at the left, » at the right; the list\'s rail keeps » over …', async () => {
    const { readFileSync } = await import('node:fs')
    const rail = readFileSync(join(HERE, 'HomeIconRail.tsx'), 'utf8')
    const start = rail.indexOf('data-home-rail-top-row="tiles"')
    expect(start).toBeGreaterThan(-1)
    const row = rail.slice(start, rail.indexOf(') : (', start))
    expect(row.indexOf('data-group-edit-open')).toBeGreaterThan(-1)
    expect(row.indexOf('data-group-edit-open')).toBeLessThan(row.indexOf('data-home-rail-open'))
    expect(rail).toContain('className={RAIL_PAIR_TOP_CLASS}')
    // Today's (the list's) top: » in the row, … under it.
    expect(rail).toContain('className={`${RAIL_BUTTON_CLASS} mt-2`}')
  })
})

describe('guard: the tiles rail\'s foot', () => {
  it('two group icons to a row, in reading order: ←/→ one group, ↑/↓ a row; the list\'s rail keeps one column', async () => {
    const { default: HomeGroupBar } = await import('./groups/HomeGroupBar')
    const { fireEvent } = await import('@testing-library/react')
    const groups = Array.from({ length: 5 }, (_, i) => ({ id: `g${i}`, name: `Group ${i}`, icon: null, order: i, recentFirst: false, pinned: [] }))
    const noop = (): void => undefined
    const { container } = render(
      <HomeGroupBar groups={groups} currentId="g0" onSelect={noop} onRename={() => 'saved' as const} onSetIcon={noop} onCreate={() => null} onDelete={noop} onSetRecentFirst={noop} onReorderGroups={noop} swipe={null} orientation="vertical" columns={2} />,
    )
    const scroller = container.querySelector('[data-group-bar-scroller]') as HTMLElement
    expect(scroller.getAttribute('data-group-bar-columns')).toBe('2')
    // The columns' centres on the pair rows' controls: 8px in, 32px buttons (8 + 16 - 11 = 13).
    expect(scroller.style.gridTemplateColumns).toBe('repeat(2, 22px)')
    expect(scroller.style.justifyContent).toBe('space-between')
    expect(scroller.style.paddingInline).toBe('13px')
    const btn = (id: string): HTMLElement => container.querySelector(`[data-group-id="${id}"]`) as HTMLElement
    expect(Array.from(container.querySelectorAll('[data-group-id]')).map((b) => b.getAttribute('data-group-id'))).toEqual(['g0', 'g1', 'g2', 'g3', 'g4'])
    btn('g0').focus()
    fireEvent.keyDown(btn('g0'), { key: 'ArrowDown' })
    expect(document.activeElement).toBe(btn('g2'))
    fireEvent.keyDown(btn('g2'), { key: 'ArrowRight' })
    expect(document.activeElement).toBe(btn('g3'))
    fireEvent.keyDown(btn('g3'), { key: 'ArrowUp' })
    expect(document.activeElement).toBe(btn('g1'))
    const { readFileSync } = await import('node:fs')
    const rail = readFileSync(join(HERE, 'HomeIconRail.tsx'), 'utf8')
    expect(rail).toContain('<HomeGroupBar {...groups.bar} orientation="vertical" columns={tiles ? 2 : 1} />')
  })

  it('the foot row is the top row mirrored: one pair-row layout for both, the line on the other side (Glass: the same short line)', async () => {
    const { RAIL_FOOT_ROW_CLASS, RAIL_PAIR_ROW_CLASS, RAIL_PAIR_TOP_CLASS } = await import('@/components/Sidebar/IconRail')
    expect(RAIL_PAIR_TOP_CLASS).toBe(`${RAIL_PAIR_ROW_CLASS} border-b border-[var(--color-border)]`)
    expect(RAIL_FOOT_ROW_CLASS).toBe(`${RAIL_PAIR_ROW_CLASS} border-t border-[var(--color-border)]`)
    expect(RAIL_PAIR_ROW_CLASS).toContain('grid-cols-[32px_1fr_32px]')
    expect(RAIL_PAIR_ROW_CLASS).toContain('px-2')
    const glass = readFileSync(join(HERE, '../../../../styles/glass/overrides.css'), 'utf8')
    expect(glass).toMatch(/\[data-rail-foot-row\][^{]*::before \{[^}]*left: 12px;[^}]*right: 12px;[^}]*top: 0;/)
    expect(glass).toMatch(/\[data-rail-top-row\][^{]*::after \{[^}]*left: 12px;[^}]*right: 12px;[^}]*bottom: 0;/)
    const rail = readFileSync(join(HERE, 'HomeIconRail.tsx'), 'utf8')
    expect(rail).toContain("className={tiles ? RAIL_FOOT_ROW_CLASS : 'flex flex-col items-center gap-0.5 mt-1'}")
    expect(rail).toContain('<div className={RAIL_PAIR_TOP_CLASS} data-rail-top-row="" data-home-rail-top-row="tiles">')
    const bottom = rail.slice(rail.indexOf('data-home-rail-bottom='))
    expect(bottom.indexOf('data-home-rail-search')).toBeLessThan(bottom.indexOf('data-home-add-open="rail"'))
    const desk = readFileSync(join(HERE, '../DesktopMode/DesktopSidebarTiles.tsx'), 'utf8')
    expect(desk).toContain('<div className={RAIL_FOOT_ROW_CLASS} data-desktop-rail-bottom="" data-rail-foot-row="">')
    const row = desk.slice(desk.indexOf('data-desktop-rail-bottom=""'))
    expect(row.indexOf('Search Workspaces')).toBeLessThan(row.indexOf('<AddMenu'))
  })

  it('the tiles run on under the foot, which hides them (16px of fade, then the nav\'s fill; Glass frosted)', async () => {
    const { readFileSync } = await import('node:fs')
    const rail = readFileSync(join(HERE, 'HomeIconRail.tsx'), 'utf8')
    expect(rail).toMatch(/<ScrollEdgeFrame[\s\S]*tint=\{HOME_NAV_EDGE_TINT\}/)
    expect(rail).toContain('style={tiles ? { marginTop: -(footOverlap + FOOT_FADE_PX), paddingTop: FOOT_FADE_PX } : undefined}')
    expect(rail).toContain("data-rail-foot-frost={tiles ? '' : undefined}")
    // The foot hides what's under it: 16px of fade, then the nav's fill at full strength (Glass frosted, Terminal solid).
    const css = readFileSync(join(HERE, 'home-rail-foot.css'), 'utf8')
    // On a layer behind the foot (::before), so the fade mask never clips what the foot holds.
    expect(css).toMatch(/\[data-rail-foot-frost\]::before \{[^}]*background: linear-gradient\(to bottom, transparent 0, var\(--tile-fill, var\(--color-bg-surface\)\) 16px\)/)
    expect(css).toMatch(/html\[data-style="glass"\] \[data-rail-foot-frost\]::before \{[^}]*backdrop-filter: blur\(var\(--material-blur\)\)/)
    expect(css).toMatch(/html\[data-style="terminal"\] \[data-rail-foot-frost\]::before \{[^}]*var\(--color-bg-surface\) 16px/)
  })
})

describe('guard: the selected tile: a line in the agent\'s colour, no plate', () => {
  it('the selected tile keeps the hover fill (no edge), with the line under its name in its own colour and a stronger name', async () => {
    const { useHomeRowOnScreen } = await import('./home-row-on-screen')
    void useHomeRowOnScreen
    const { home, rows } = setup(false)
    useProjectsStore.setState({ activeProjectId: 'p-a1' } as never)
    const { container } = render(<HomeTileGrid home={home} rows={rows} />)
    const sel = container.querySelector('[data-home-tile^="a1::"]') as HTMLElement
    expect(sel.getAttribute('aria-current')).toBe('true')
    expect(sel.getAttribute('data-sel-line')).toBe('name')
    // Its own colour (#123456 here), moved to 3:1 on the sidebar when it needs it.
    expect(sel.style.getPropertyValue('--dsl-sel')).toMatch(/^#[0-9a-f]{6}$/)
    expect(sel.querySelector('.dsl-label > [data-tile-name] + .dsl-sel-name')).not.toBeNull()
    expect((sel.querySelector('[data-tile-name]') as HTMLElement).style.fontWeight).toBe('700')
    const other = container.querySelector('[data-home-tile^="a2::"]') as HTMLElement
    expect((other.querySelector('[data-tile-name]') as HTMLElement).style.fontWeight).toBe('600')
    const { readFileSync } = await import('node:fs')
    const css = readFileSync(join(HERE, '../DesktopMode/desktop-sidebar-tiles.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, ' ')
    // The hover's fill, kept, with no edge; the line one length for every agent, centred.
    expect(await cssBody('.dsl-root .dsl-tile[aria-current="true"] > .dsl-plate')).toMatch(/^[^}]*background:\s*var\(--dsl-plate-hover\);?\s*$/)
    expect(await cssBody('.dsl-root .dsl-sel-name')).toMatch(/align-self:\s*center/)
    const { underlineLength, UNDERLINE_PX, UNDERLINE_REF_PICTURE, gridLayout } = await import('@/lib/desktop-mode/sidebar-tiles')
    expect(UNDERLINE_PX).toBe(32)
    expect(gridLayout(248).picture).toBe(UNDERLINE_REF_PICTURE)
    expect(underlineLength(UNDERLINE_REF_PICTURE)).toBe(32)
    // Never longer than that (the rails' 55 and 58px pictures), never under 20px.
    expect([underlineLength(55), underlineLength(58), underlineLength(30), underlineLength(10)]).toEqual([32, 32, 21, 20])
    const lines = Array.from(container.querySelectorAll<HTMLElement>('.dsl-sel-name')).map((l) => l.style.width)
    expect(new Set(lines).size).toBe(1)
    expect(await cssBody('.dsl-root .dsl-tile[aria-current="true"] .dsl-sel')).toMatch(/background:\s*var\(--dsl-sel\)/)
    expect(await cssBody('.dsl-root .dsl-sel')).toMatch(/height:\s*2px[\s\S]*min-width:\s*20px/)
    // Hover keeps its light plate; focus keeps the Glass offset ring for the selected tile.
    expect(await cssBody('.dsl-root .dsl-tile:hover > .dsl-plate')).toMatch(/background:\s*var\(--dsl-plate-hover\)/)
    expect(css).toContain('html[data-style="glass"] .dsl-root .dsl-tile[aria-current="true"]:focus-visible::after')
  })

  it('the line\'s colour holds 3:1 on the sidebar: kept when it does, moved toward white on dark and black on light', async () => {
    const { selectedLineColour, contrastOf, SELECTED_LINE_AT } = await import('@/lib/desktop-mode/sidebar-tiles')
    expect(SELECTED_LINE_AT).toBe('name')
    const hex = (h: string): [number, number, number] => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16)) as [number, number, number]
    const dark: [number, number, number] = [28, 28, 30]
    const light: [number, number, number] = [255, 255, 255]
    expect(selectedLineColour('#22c55e', dark)).toBe('#22c55e')
    const slate = selectedLineColour('#475569', dark)
    expect(slate).not.toBe('#475569')
    expect(contrastOf(hex(slate), dark)).toBeGreaterThanOrEqual(3)
    const yellow = selectedLineColour('#facc15', light)
    expect(contrastOf(hex(yellow), light)).toBeGreaterThanOrEqual(3)
    expect(selectedLineColour('var(--color-text-muted)', dark)).toBe('var(--color-text-muted)')
    expect(selectedLineColour('#475569', null)).toBe('#475569')
  })
})

describe('guard: Home with tiles off is today\'s', () => {
  it('HomeSidebar and HomeIconRail draw tiles only when asked', async () => {
    const { readFileSync } = await import('node:fs')
    const read = (f: string): string => readFileSync(join(HERE, f), 'utf8')
    const side = read('./HomeSidebar.tsx')
    const rail = read('./HomeIconRail.tsx')
    expect(side).toContain('export default function HomeSidebar({ tiles = false }')
    expect(side).toMatch(/\{tiles \? \([\s\S]*<HomeTileGrid[\s\S]*\) : \([\s\S]*<HomeRowItems home=\{home\} drag=\{\{ reorder: rowDrag, listRef, onDrop: dropHomeRow \}\} \/>/)
    expect(rail).toContain('export default function HomeIconRail({ tiles = false }')
    expect(rail).toContain("width: tiles ? TILE_RAIL_WIDTH : `var(--k2-rail-w, ${RAIL_WIDTH}px)`")
    expect(rail).toMatch(/\{tiles && home\.rows\.length > 0 \? \([\s\S]*<HomeRailTiles home=\{home\}[\s\S]*\) : \([\s\S]*<RailRows home=\{home\} \/>/)
  })
})
