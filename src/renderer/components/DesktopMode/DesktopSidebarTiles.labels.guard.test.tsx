// @vitest-environment jsdom
// Desktop mode's sidebar tiles: names, labels, selection and edges, fail loud:
//   - the rail's Active zone: named tiles in one column, on the big tiles' axis;
//   - the collapsed focus group: a group glyph and an edge (never an agent
//     tile's look), its name in the tip whatever the setting and in the
//     accessible name;
//   - a long name is cut at its end; the full name stays in the tip and the
//     accessible name;
//   - the selected tile's edge holds 3:1 on the sidebar in all four looks;
//   - the open grid's plates run the rows' 12px edges, and the picker row
//     shares the footer's right edges;
//   - Terminal: the open foot's picker is cut; the count chips are one cut
//     box in both schemes; » is drawn as search and + are.
// With the mode off nothing changes: the shared picker draws no cut.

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
vi.mock('@/components/SetupChecklist/SetupChecklist', async (orig) => ({
  ...(await orig<object>()),
  SetupChecklist: () => null,
  SetupChecklistRailButton: () => null,
}))
vi.mock('@/components/GrokBots/GrokBotRows', async (orig) => ({ ...(await orig<object>()), GrokBotSidebarSection: () => null }))

import { DesktopRailTiles, DesktopSidebarTiles } from './DesktopSidebarTiles'
import FocusGroupDropdown from '@/components/Sidebar/FocusGroupDropdown'
import { NAV_COLLAPSE_GAP_PX } from '@/components/Sidebar/SidebarCollapseButton'
import { NavCountTag } from '@/components/Sidebar/NavSection'
import { useProjectsStore } from '@/stores/projects'
import { gridLayout } from '@/lib/desktop-mode/sidebar-tiles'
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

const project = (id: string, pinned: number, tabOrder: number, focusGroupId: string | null = null) => ({
  id,
  name: id,
  handle: id,
  path: `/sample/${id}`,
  color: '#0f766e',
  pinned,
  tabOrder,
  focusGroupId,
  iconUrl: null,
  heartbeatEnabled: 0,
  manuallyActive: 0,
  workspaces: [{ id: `w-${id}`, projectId: id }],
})
type ProjectsPatch = Partial<ReturnType<typeof useProjectsStore.getState>>

beforeEach(() => {
  // Names measure 7px a character (no canvas in jsdom).
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null)
  active.list = []
  useHoverTipsStore.setState({ shown: true })
  useSidebarStore.setState({ isCollapsed: true })
  useFocusGroupsStore.setState({ focusGroupsEnabled: false, activeFocusGroupId: null, focusGroups: [] })
  useProjectsStore.setState({
    projects: [project('alpha', 1, 0), project('bravo', 0, 1), project('charlie', 0, 2)],
    activeProjectId: 'alpha',
  } as unknown as ProjectsPatch)
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

const groupsOn = (): void => {
  useFocusGroupsStore.setState({
    focusGroupsEnabled: true,
    activeFocusGroupId: 'g1',
    focusGroups: [{ id: 'g1', name: 'Studio work', color: '#0f766e', tabOrder: 0, createdAt: 0 }],
  } as unknown as Partial<ReturnType<typeof useFocusGroupsStore.getState>>)
  useProjectsStore.setState({
    projects: [project('alpha', 1, 0, 'g1'), project('bravo', 0, 1, 'g1'), project('charlie', 0, 2)],
  } as unknown as ProjectsPatch)
}

describe('desktop sidebar tiles: the rail names what it shows', () => {
  it("guard: the rail's Active tiles carry their names, one column on the big tiles' axis", () => {
    active.list = [project('analytics', 0, 5), project('support', 0, 6), project('infra', 0, 7)]
    const { container } = render(<DesktopRailTiles />)
    const zone = container.querySelector('[data-desktop-rail-active]') as HTMLElement
    expect(zone).not.toBeNull()
    const tiles = Array.from(zone.querySelectorAll<HTMLElement>('[data-sidebar-tile]'))
    expect(tiles.map((t) => t.querySelector('[data-tile-name]')?.textContent)).toEqual(['analytics', 'support', 'infra'])
    const big = container.querySelector<HTMLElement>('[data-desktop-rail-scroll] [data-sidebar-tile]')!
    for (const t of tiles) expect(t.style.width, t.getAttribute('data-sidebar-tile')!).toBe(big.style.width)
    const column = zone.firstElementChild as HTMLElement
    expect(column.className).toMatch(/(^|\s)flex-col(\s|$)/)
    expect(column.className).toMatch(/(^|\s)items-center(\s|$)/)
    expect(column.style.gridTemplateColumns).toBe('')
  })

  it('guard: the collapsed focus group reads as a group and names it, tips on or off', () => {
    groupsOn()
    useHoverTipsStore.setState({ shown: false })
    const { container } = render(<DesktopRailTiles />)
    const g = container.querySelector<HTMLElement>('[data-focus-group-compact]')!
    expect(g).not.toBeNull()
    expect(g.getAttribute('aria-label')).toMatch(/^Focus group: Studio work/)
    expect(g.getAttribute('title')).toBe('Focus group: Studio work')
    // A group's glyph and an edge, never an agent tile's avatar.
    expect(g.querySelector('[data-focus-group-glyph]')).not.toBeNull()
    expect(g.querySelector('[data-k2-avatar]')).toBeNull()
    expect(g.className).toMatch(/(^|\s)border(\s|$)/)
    expect(g.getAttribute('data-k2-chamfer')).toBe('control')
  })

  it('guard: a long name is cut at its end; the full name stays in the tip and the accessible name', () => {
    const full = 'research-notes-archive'
    useProjectsStore.setState({ projects: [{ ...project('r', 0, 0), name: full }] } as unknown as ProjectsPatch)
    for (const shown of [true, false]) {
      useHoverTipsStore.setState({ shown })
      const { container } = render(<DesktopRailTiles />)
      const tile = container.querySelector<HTMLElement>('[data-sidebar-tile="r"]')!
      const name = tile.querySelector('[data-tile-name]')?.textContent ?? ''
      expect(name.endsWith('…'), name).toBe(true)
      expect(name.length).toBeGreaterThan(2)
      expect(full.startsWith(name.slice(0, -1)), name).toBe(true)
      expect(tile.getAttribute('title')).toBe(full)
      expect(tile.getAttribute('aria-label')?.startsWith(full)).toBe(true)
      cleanup()
    }
  })

  it('guard: » is drawn as search and + are (no filled plate)', () => {
    const { container } = render(<DesktopRailTiles />)
    const open = container.querySelector<HTMLElement>('[aria-label="Open workspaces sidebar"]')!
    const search = container.querySelector<HTMLElement>('[aria-label="Search Workspaces (⌘K)"]')!
    expect(open).not.toBeNull()
    expect(open.className).toBe(search.className)
    expect(open.className).not.toMatch(/(^|\s)bg-/)
  })
})

describe('desktop sidebar tiles: the open sidebar shares its edges', () => {
  it("guard: the grid keeps the phone's spacing, scaled: a tile is its whole cell, equal room left and right", () => {
    const { container } = render(<DesktopSidebarTiles />)
    const metrics = JSON.parse(container.querySelector('[data-desktop-sidebar-tiles]')!.getAttribute('data-dsl-metrics')!)
    const g = gridLayout(metrics.sidebarWidth as number)
    expect(metrics.cell).toBe(g.tile)
    expect(metrics.picture).toBe(g.picture)
    const tiles = Array.from(container.querySelectorAll<HTMLElement>('[data-desktop-sidebar-grid] [data-sidebar-tile]'))
    expect(tiles.length).toBeGreaterThan(0)
    for (const t of tiles) expect(parseFloat(t.style.width)).toBeCloseTo(g.tile, 1)
    const grid = container.querySelector('[data-desktop-sidebar-grid]') as HTMLElement
    expect(parseFloat(grid.style.paddingLeft)).toBe(g.side)
    expect(parseFloat(grid.style.paddingRight)).toBe(g.side)
    expect(parseFloat(grid.style.columnGap)).toBe(g.colGap)
    expect(parseFloat(grid.style.rowGap || '0')).toBe(g.rowGap)
  })

  it("guard: the picker row shares the footer's right edges: the footer's gap, a 32px button", () => {
    groupsOn()
    const { container } = render(<DesktopSidebarTiles />)
    const row = container.querySelector<HTMLElement>('[data-dsl-picker-foot]')!
    expect(row.style.gap).toBe(`${NAV_COLLAPSE_GAP_PX}px`)
    expect(row.className).toMatch(/(^|\s)px-3(\s|$)/)
    const search = row.querySelector<HTMLElement>('[aria-label="Command Palette (⌘K)"]')!
    expect(search.className).toMatch(/(^|\s)w-8(\s|$)/)
    expect(search.className).toMatch(/(^|\s)h-8(\s|$)/)
    expect(search.hasAttribute('data-nav-control')).toBe(true)
  })

  it("guard: Terminal: the open foot's focus group picker is cut; the shared picker without it is not", () => {
    groupsOn()
    const { container } = render(<DesktopSidebarTiles />)
    const trigger = container.querySelector('[data-dsl-picker-foot] [data-focus-group-trigger]')!
    expect(trigger.getAttribute('data-k2-chamfer')).toBe('control')
    cleanup()
    const plain = render(<FocusGroupDropdown options={[{ id: 'g1', name: 'Studio work', count: 2 }]} value="g1" onChange={() => {}} />)
    expect(plain.container.querySelector('[data-focus-group-trigger]')!.hasAttribute('data-k2-chamfer')).toBe(false)
  })

  it('guard: Terminal: the count chips beside ACTIVE and the group name are one cut box in both schemes', () => {
    const rules = tilesCss()
    const rule = rules.find(
      ([sel]) =>
        sel.split(',').some((p) => p.includes('html[data-style="terminal"]') && p.includes('.dsl-root') && p.includes('[data-nav-count-tag]')) &&
        sel.split(',').some((p) => p.includes('html[data-style="terminal"]') && p.includes('.dsl-root') && p.includes('[data-picker-count]')),
    )
    expect(rule, 'a Terminal rule for both chips').toBeTruthy()
    const body = rule![1]
    expect(body).toMatch(/background:\s*var\(--color-wash-2\)/)
    expect(body).toMatch(/border-color:\s*transparent/)
    // The cut is the shared chamfer's chip cut, asked for here only.
    expect(body).not.toContain('clip-path')
    expect(noComments(read('DesktopSidebarTiles.tsx'))).toContain('<ActiveBar cutCount />')
    groupsOn()
    const { container } = render(<DesktopSidebarTiles />)
    expect(container.querySelector('[data-dsl-picker-foot] [data-picker-count]')!.getAttribute('data-k2-chamfer')).toBe('chip')
    cleanup()
    const tag = render(<NavCountTag count={3} />).container.querySelector('[data-nav-count-tag]')!
    expect(tag.hasAttribute('data-k2-chamfer')).toBe(false)
    cleanup()
    expect(render(<NavCountTag count={3} cut />).container.querySelector('[data-nav-count-tag]')!.getAttribute('data-k2-chamfer')).toBe('chip')
    cleanup()
    const plain = render(<FocusGroupDropdown options={[{ id: 'g1', name: 'Studio work', count: 2 }]} value="g1" onChange={() => {}} />)
    expect(plain.container.querySelector('[data-picker-count]')!.hasAttribute('data-k2-chamfer')).toBe(false)
  })
})

// ── The selected tile's edge, from the shipped tokens ──────────────────────

const repo = join(HERE, '..', '..', '..', '..')
const styles = readFileSync(join(repo, 'src/renderer/styles.generated.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, ' ')

/** The custom properties `<html data-style data-palette>` gets from the
 *  plain style and palette blocks, in source order. */
function declsFor(style: string, palette: string): Map<string, string> {
  const want = new Set([':root', `[data-style="${style}"]`, `[data-style="${style}"][data-palette="${palette}"]`])
  const out = new Map<string, string>()
  for (const m of styles.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    if (!m[1].split(',').map((s) => s.trim()).some((s) => want.has(s))) continue
    for (const d of m[2].split(';')) {
      const i = d.indexOf(':')
      if (i > 0 && d.slice(0, i).trim().startsWith('--')) out.set(d.slice(0, i).trim(), d.slice(i + 1).trim())
    }
  }
  return out
}

function resolve(value: string, decls: Map<string, string>, depth = 0): string {
  if (depth > 20) throw new Error(`var() loop resolving ${value}`)
  const at = value.indexOf('var(')
  if (at < 0) return value
  let level = 0
  let comma = -1
  let end = -1
  for (let i = at + 4; i < value.length; i++) {
    const c = value[i]
    if (c === '(') level++
    else if (c === ')') {
      if (level === 0) {
        end = i
        break
      }
      level--
    } else if (c === ',' && level === 0 && comma < 0) comma = i
  }
  const name = value.slice(at + 4, comma < 0 ? end : comma).trim()
  const fallback = comma < 0 ? null : value.slice(comma + 1, end).trim()
  const own = decls.get(name)
  const sub = own !== undefined ? resolve(own, decls, depth + 1) : fallback !== null ? resolve(fallback, decls, depth + 1) : `<unset ${name}>`
  return resolve(value.slice(0, at) + sub + value.slice(end + 1), decls, depth + 1)
}

type RGBA = [number, number, number, number]
const NAMED: Record<string, RGBA> = { white: [255, 255, 255, 1], black: [0, 0, 0, 1], transparent: [0, 0, 0, 0] }

/** Hex, rgb()/rgba(), a name, or color-mix(in srgb, A p%, B). */
function colour(v: string): RGBA {
  const s = v.trim()
  if (NAMED[s]) return NAMED[s]
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(s)
  if (hex) {
    const h = hex[1].length === 3 ? hex[1].replace(/./g, (c) => c + c) : hex[1]
    return [parseInt(h.slice(0, 2), 16), parseInt(h.slice(2, 4), 16), parseInt(h.slice(4, 6), 16), 1]
  }
  const rgb = /^rgba?\(([^)]*)\)$/.exec(s)
  if (rgb) {
    const p = rgb[1].split(/[,\s/]+/).filter(Boolean).map(Number)
    return [p[0], p[1], p[2], p[3] ?? 1]
  }
  const mix = /^color-mix\(in srgb,\s*(.+?)\s+(\d+(?:\.\d+)?)%\s*,\s*(.+)\)$/.exec(s)
  if (mix) {
    const a = colour(mix[1])
    const b = colour(mix[3])
    const t = Number(mix[2]) / 100
    return [0, 1, 2, 3].map((i) => a[i] * t + b[i] * (1 - t)) as RGBA
  }
  throw new Error(`can't read the colour ${s}`)
}

const over = (fg: RGBA, bg: RGBA): RGBA => [0, 1, 2].map((i) => fg[i] * fg[3] + bg[i] * (1 - fg[3])).concat(1) as RGBA
const lum = (c: RGBA): number => {
  const f = (x: number): number => {
    const v = x / 255
    return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4)
  }
  return 0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])
}
const ratio = (a: RGBA, b: RGBA): number => {
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p)
  return (x + 0.05) / (y + 0.05)
}

/** --dsl-sel-edge for a look: the last rule in the tiles' styles that
 *  declares it and whose html conditions match. */
function selEdgeFor(style: string, scheme: string): string | null {
  let out: string | null = null
  for (const [sel, body] of tilesCss()) {
    const m = /--dsl-sel-edge:\s*([^;]+)/.exec(body)
    if (!m) continue
    const applies = sel.split(',').some((part) => {
      const st = /\[data-style="([^"]+)"\]/.exec(part)?.[1]
      const sc = /\[data-scheme="([^"]+)"\]/.exec(part)?.[1]
      return (!st || st === style) && (!sc || sc === scheme)
    })
    if (applies) out = m[1].trim()
  }
  return out
}

describe('desktop sidebar tiles: the selected tile stands out', () => {
  it("guard: the selected tile keeps the hover's fill with no edge, and a line in the agent's colour under its name", () => {
    const plate = tilesCss().find(([sel]) => sel.split(',').some((p) => /\.dsl-root \.dsl-tile\[aria-current="true"\] > \.dsl-plate$/.test(p.trim())))
    expect(plate, 'the selected plate rule').toBeTruthy()
    expect(plate![1]).toMatch(/background:\s*var\(--dsl-plate-hover\)/)
    expect(plate![1]).not.toMatch(/border/)
    const line = tilesCss().find(([sel]) => sel.trim() === '.dsl-root .dsl-tile[aria-current="true"] .dsl-sel')
    expect(line, 'the selected line rule').toBeTruthy()
    expect(line![1]).toMatch(/background:\s*var\(--dsl-sel\)/)
  })

  const LOOKS: Array<[string, string, string, string]> = [
    ['Terminal dark', 'terminal', 'charcoal', 'dark'],
    ['Terminal light', 'terminal', 'paper', 'light'],
    ['Glass dark', 'glass', 'obsidian', 'dark'],
    ['Glass light', 'glass', 'veil', 'light'],
  ]
  for (const [name, style, palette, scheme] of LOOKS) {
    it(`guard: ${name}: the selection edge is at least 3:1 on the sidebar, from a theme token`, () => {
      const edge = selEdgeFor(style, scheme)
      expect(edge, 'a --dsl-sel-edge for this look').toMatch(/^var\(--color-[a-z-]+\)$/)
      const decls = declsFor(style, palette)
      const page = colour(resolve('var(--tile-fill)', decls))
      const e = over(colour(resolve(edge!, decls)), page)
      expect(ratio(e, page)).toBeGreaterThanOrEqual(3)
    })
  }

  it("guard: dark Glass draws no control-edge outline: its selection edge isn't the control edge", () => {
    const edge = selEdgeFor('glass', 'dark')
    expect(edge).toBeTruthy()
    expect(edge).not.toBe('var(--color-control-edge)')
  })
})

// ── The foot and the chips, per look ───────────────────────────────────────

/** The rule whose every listed selector part is in one comma list, each part under the look and `.dsl-root`. */
const ruleFor = (look: string, parts: string[]): string | undefined =>
  tilesCss().find(([sel]) =>
    parts.every((want) => sel.split(',').some((p) => p.includes(`html[data-style="${look}"]`) && p.includes('.dsl-root') && p.includes(want))),
  )?.[1]

describe('desktop sidebar tiles: the foot and the count chips', () => {
  it("guard: Glass: the count chips beside ACTIVE and the group name are the Glass badge, the digit centred", () => {
    const body = ruleFor('glass', ['[data-nav-count-tag]', '[data-picker-count]'])
    expect(body, 'a Glass rule for both chips').toBeTruthy()
    expect(body).toMatch(/border-radius:\s*var\(--radius-badge\)/)
    expect(body).toMatch(/background:\s*var\(--color-wash-2\)/)
    expect(body).toMatch(/display:\s*inline-flex/)
    expect(body).toMatch(/align-items:\s*center/)
    expect(body).toMatch(/justify-content:\s*center/)
    expect(body).toMatch(/line-height:\s*1(;|\s|$)/)
    expect(body).toMatch(/font-family:\s*inherit/)
  })

  it("guard: Terminal: the open foot's picker draws Add's edge (the control edge)", () => {
    const body = ruleFor('terminal', ['[data-dsl-picker-foot] [data-nav-picker]'])
    expect(body, "a Terminal rule for the foot's picker").toBeTruthy()
    expect(body).toMatch(/border-color:\s*var\(--color-control-edge\)/)
  })

  it('guard: Terminal: the open foot draws « bare, as search beside the picker and the rail\'s foot are', () => {
    const body = ruleFor('terminal', ['[data-nav-footer] [data-nav-collapse]'])
    expect(body, 'a Terminal rule for the footer\'s «').toBeTruthy()
    expect(body).toMatch(/border-color:\s*transparent/)
    groupsOn()
    useSidebarStore.setState({ isCollapsed: false })
    const { container } = render(<DesktopSidebarTiles />)
    const search = container.querySelector<HTMLElement>('[data-dsl-picker-foot] [aria-label="Command Palette (⌘K)"]')!
    expect(search.className).not.toMatch(/(^|\s)border(\s|-)/)
    expect(container.querySelector('[data-nav-footer] [data-nav-collapse]')).not.toBeNull()
  })

  it("guard: Terminal: the rail's scroll fades at each end into a clear band, so no slice of a square tile shows", () => {
    const body = tilesCss().find(([sel]) => sel.includes('html[data-style="terminal"]') && sel.includes('.dsl-rail-scroll'))?.[1]
    expect(body, "a Terminal rule for the rail's fade").toBeTruthy()
    for (const prop of ['-webkit-mask-image', 'mask-image']) {
      const m = body!.match(new RegExp(`(?:^|[;\\s])${prop.replace(/-/g, '\\-')}:\\s*([^;]+);`))
      expect(m, prop).toBeTruthy()
      const g = m![1]
      expect(g).toMatch(/^linear-gradient\(to bottom,/)
      // A clear band at the top, then the fade; the fade, then a clear band at the bottom.
      expect(g).toMatch(/transparent 0, transparent [1-9]\d*px, black \d+px/)
      expect(g).toMatch(/black calc\(100% - \d+px\), transparent calc\(100% - [1-9]\d*px\), transparent 100%\)$/)
    }
  })
})
