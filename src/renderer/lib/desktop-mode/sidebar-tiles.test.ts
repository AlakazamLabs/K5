// @vitest-environment jsdom
// Desktop mode's sidebar as agent tiles: the pure rules, fail loud.
//   - the order is today's nav order (pins, then the list under the focus
//     group picker), by the nav's own rule; status never moves an agent;
//   - sizes are the phone's Home tile, scaled; the open grid its spacing;
//   - one mark by the desktop's rank;
//   - the open form's drag reads a grid then rows in reading order.

import { describe, expect, it } from 'vitest'
import { navListedProjects } from '@/components/Sidebar/Sidebar'
import { workingAgents, type RetiredInfo } from '@/lib/agent-retire'
import { DROP_LINE_CAP_PX } from '@/components/Sidebar/row-drag-reorder'
import {
  PILL_ABOVE,
  PILL_MAX,
  PILL_TILE_MARGIN,
  RAIL_PLATE_INSET,
  dropMarkAt,
  gridLayout,
  gridPicture,
  pillMarkPlace,
  pillMaxWidth,
  pillNameGap,
  railActivePicture,
  railPicture,
  readingOrderGap,
  tileMark,
  tileInitials,
  tileMetrics,
  tileZones,
  type ZoneItemBox,
} from './sidebar-tiles'

type P = { id: string; pinned: number; focusGroupId: string | null }
const p = (id: string, pinned: number, focusGroupId: string | null): P => ({ id, pinned, focusGroupId })
const FIXTURE: P[] = [
  p('a', 0, 'g1'),
  p('b', 1, null),
  p('c', 0, null),
  p('d', 1, 'g2'),
  p('e', 0, 'g2'),
  p('f', 0, 'g1'),
  p('g', 1, 'g1'),
]

describe('sidebar tiles: order', () => {
  it("guard: the order is today's nav order, for every focus group pick", () => {
    for (const group of [null, 'g1', 'g2', 'none']) {
      const { pinned, rest } = tileZones(FIXTURE, group)
      const today = [...FIXTURE.filter((x) => x.pinned), ...navListedProjects(FIXTURE, group)]
      expect([...pinned, ...rest].map((x) => x.id), String(group)).toEqual(today.map((x) => x.id))
    }
  })

  it('guard: pins come first in the store order; nothing else moves an agent', () => {
    const { pinned, rest } = tileZones(FIXTURE, null)
    expect(pinned.map((x) => x.id)).toEqual(['b', 'd', 'g'])
    expect(rest.map((x) => x.id)).toEqual(['a', 'c', 'e', 'f'])
    // The order reads only the projects and the group: no status goes in.
    expect(tileZones.length).toBe(2)
  })

  it('guard: a retired agent is in neither zone, as in the nav', () => {
    const gone: RetiredInfo = { at: 1, note: '', successor: '' }
    const withRetired: (P & { retired?: RetiredInfo | null })[] = [
      ...FIXTURE,
      { ...p('r1', 1, null), retired: gone },
      { ...p('r2', 0, null), retired: gone },
      { ...p('r3', 0, 'g1'), retired: gone },
      { ...p('w', 0, null), retired: null },
    ]
    for (const group of [null, 'g1', 'g2']) {
      const { pinned, rest } = tileZones(withRetired, group)
      // The nav's pins and its list under the picker (Sidebar.tsx).
      const today = [...workingAgents(withRetired).filter((x) => x.pinned), ...navListedProjects(withRetired, group)]
      expect([...pinned, ...rest].map((x) => x.id), String(group)).toEqual(today.map((x) => x.id))
      expect([...pinned, ...rest].some((x) => x.retired), String(group)).toBe(false)
    }
    expect(tileZones(withRetired, null).rest.map((x) => x.id)).toEqual(['a', 'c', 'e', 'f', 'w'])
  })
})

describe("sidebar tiles: sizes (the phone's Home tile)", () => {
  it('guard: the collapsed rail at 84px (Glass, 82 inside its edges) and 78px (Terminal, 77): equal room each side, the dot clear of the picture inside the plate', () => {
    expect(railPicture(82)).toBe(52)
    expect(railPicture(77)).toBe(49)
    for (const inner of [77, 78, 80, 81, 82, 83, 86, 90]) {
      const p = railPicture(inner)
      const side = (inner - p) / 2
      expect(Number.isInteger(side), String(inner)).toBe(true)
      const m = tileMetrics(p)
      // The dot's box starts inside the plate (4px in) and ends before the picture.
      expect(side - m.dotPull, String(inner)).toBeGreaterThanOrEqual(RAIL_PLATE_INSET + 0.5)
      expect(m.dotPull - m.dot, String(inner)).toBeGreaterThan(0)
    }
    expect(railActivePicture(87)).toBe(30)
  })

  it("guard: a tile's measures are the phone's on its 74px picture: a 20px mark box with a 2.5px ring, a 10px plain dot 14px out, 12px names, a 6px pulse", () => {
    expect(tileMetrics(74)).toMatchObject({ mark: 15, ring: 2.5, dot: 10, dotPull: 14, name: 12, markInset: 1, pulse: 6 })
    expect(tileMetrics(52)).toMatchObject({ mark: 10, ring: 2, dot: 7, dotPull: 10, name: 12, markInset: 0.5, pulse: 4 })
    expect(pillNameGap(74)).toBe(13)
    expect(pillNameGap(52)).toBe(12)
    expect(pillMaxWidth(110)).toBe(PILL_MAX)
    expect(pillMaxWidth(74)).toBe(68)
    expect(pillMarkPlace(74)).toEqual({ right: -2, bottom: 12 })
    for (const pic of [44, 49, 52, 63, 74]) expect(pillMarkPlace(pic).bottom, String(pic)).toBeGreaterThan(PILL_ABOVE)
  })

  it("guard: the open grid is the phone's (74px pictures, 37px between, 14px rows) when wide enough, and scales down together", () => {
    const wide = gridLayout(400)
    expect(wide).toMatchObject({ scale: 1, picture: 74, tile: 110, colGap: 29, side: 6, nameGap: 8 })
    // The phone's cell is its picture and 14px of dot room each side, the
    // cells 37px apart; each tile here is that cell and 4px of plate.
    expect(wide.tile - 2 * 4 - wide.picture).toBe(2 * 14)
    expect(wide.colGap + 2 * 4).toBe(37)
    expect(wide.rowGap + 2 * wide.padY).toBe(14)
    expect(gridLayout(240)).toMatchObject({ picture: 44, side: 4, nameGap: 5 })
    expect(gridLayout(340)).toMatchObject({ picture: 63, side: 4, nameGap: 7 })
    for (const w of [200, 240, 280, 340, 396, 480]) {
      const g = gridLayout(w)
      // Equal room left and right, and the three tiles fill the width.
      expect(g.side * 2 + 3 * g.tile + 2 * g.colGap, String(w)).toBeCloseTo(w, 1)
      expect(g.side, String(w)).toBeGreaterThanOrEqual(4)
      // The plate holds the dot clear of the picture.
      expect((g.tile - g.picture) / 2, String(w)).toBeGreaterThan(tileMetrics(g.picture).dotPull)
    }
    expect(gridPicture(240)).toBe(44)
  })

  it("guard: the server pill may be wider than the picture (its words keep 11px), never past the tile less its margin, so \"Studio\" shows whole", () => {
    // "Studio" at 11px in Terminal's mono with the pill's 7px of room and
    // its 1px edges is about 56px; Glass's face is narrower.
    const STUDIO_TERMINAL = 56
    const tiles = { rail78: 77 - 8, rail84: 82 - 8, grid240: gridLayout(240).tile, grid340: gridLayout(340).tile, grid238: gridLayout(238).tile }
    for (const [where, tile] of Object.entries(tiles)) {
      const max = pillMaxWidth(tile)
      expect(max, where).toBeGreaterThanOrEqual(STUDIO_TERMINAL)
      expect(max + 2 * PILL_TILE_MARGIN, where).toBeLessThanOrEqual(tile)
      // Wider than the picture where the picture is small.
      expect(max, where).toBeLessThanOrEqual(PILL_MAX)
    }
    expect(pillMaxWidth(tiles.rail78)).toBeGreaterThan(railPicture(77))
    expect(pillMaxWidth(tiles.grid240)).toBeGreaterThan(gridLayout(240).picture)
  })

  it("guard: two letters by the phone's rule (the first two words' first letters)", () => {
    expect(tileInitials('design-system-library')).toBe('DS')
    expect(tileInitials('website')).toBe('W')
    expect(tileInitials('research notes')).toBe('RN')
    expect(tileInitials('my_agent')).toBe('MA')
    expect(tileInitials('  ')).toBe('?')
    expect(tileInitials('\u{1F680} launch')).toBe('\u{1F680}L')
  })
})

describe('sidebar tiles: one mark, by rank', () => {
  it('needs-you > failed > done > working > monitoring; idle, live and reaped show none', () => {
    expect(tileMark({ status: 'needs-you', working: true })).toBe('needs-you')
    expect(tileMark({ status: 'failed', working: true })).toBe('failed')
    expect(tileMark({ status: 'done', working: true })).toBe('done')
    expect(tileMark({ status: 'monitoring', working: true })).toBe('working')
    expect(tileMark({ status: 'monitoring', working: false })).toBe('monitoring')
    for (const status of ['idle', 'live', 'reaped', 'no-update']) expect(tileMark({ status, working: false })).toBeNull()
  })
})

describe('sidebar tiles: drag in the open form', () => {
  // Three grid cells in a row, two more in the next, then two rows.
  const cell = (col: number, row: number): ZoneItemBox => ({ left: 12 + col * 72, right: 84 + col * 72, top: 8 + row * 88, bottom: 94 + row * 88, grid: true })
  const row = (i: number): ZoneItemBox => ({ left: 0, right: 240, top: 200 + i * 49, bottom: 248 + i * 49, grid: false })
  const items = [cell(0, 0), cell(1, 0), cell(2, 0), cell(0, 1), cell(1, 1), row(0), row(1)]

  it('reads the grid left to right, then down, then the rows', () => {
    expect(readingOrderGap(items, 20, 40)).toBe(0)
    expect(readingOrderGap(items, 60, 40)).toBe(1)
    expect(readingOrderGap(items, 230, 40)).toBe(3)
    expect(readingOrderGap(items, 20, 120)).toBe(3)
    expect(readingOrderGap(items, 230, 120)).toBe(5)
    expect(readingOrderGap(items, 100, 230)).toBe(6)
    expect(readingOrderGap(items, 100, 400)).toBe(7)
  })

  it('marks a gap between cells with a bar, between rows with a line', () => {
    const origin = { left: 0, top: 0 }
    expect(dropMarkAt(items, 1, origin)).toEqual({ kind: 'v', left: 84, top: 12, height: 78 })
    // After the grid's last cell: a bar at its right edge.
    expect(dropMarkAt(items, 5, origin)).toEqual({ kind: 'v', left: 156, top: 100, height: 78 })
    expect(dropMarkAt(items, 6, origin)).toEqual({ kind: 'h', top: 248.5 })
    expect(dropMarkAt(items, 7, origin)).toEqual({ kind: 'h', top: 297 - DROP_LINE_CAP_PX / 2 })
    expect(dropMarkAt([], 0, origin)).toBeNull()
  })

  it("guard: the line at either end of the rows stays half a cap inside the list, as the rows' own line", () => {
    const origin = { left: 0, top: 0 }
    const flush: ZoneItemBox[] = [
      { left: 0, right: 240, top: 0, bottom: 48, grid: false },
      { left: 0, right: 240, top: 49, bottom: 97, grid: false },
    ]
    // The first row at the list's top edge: the line half a cap below it.
    expect(dropMarkAt(flush, 0, origin)).toEqual({ kind: 'h', top: DROP_LINE_CAP_PX / 2 })
    // After the last row (the list's foot): half a cap above its bottom.
    expect(dropMarkAt(flush, 2, origin)).toEqual({ kind: 'h', top: 97 - DROP_LINE_CAP_PX / 2 })
  })
})
