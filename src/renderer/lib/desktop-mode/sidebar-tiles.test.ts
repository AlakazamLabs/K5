// @vitest-environment jsdom
// Desktop mode's sidebar as agent tiles: the pure rules, fail loud.
//   - the order is today's nav order (pins, then the list under the focus
//     group picker), by the nav's own rule; status never moves an agent;
//   - sizes follow the watch's TileMetrics rule;
//   - one mark by the desktop's rank;
//   - the open form's drag reads a grid then rows in reading order.

import { describe, expect, it } from 'vitest'
import { navListedProjects } from '@/components/Sidebar/Sidebar'
import { workingAgents, type RetiredInfo } from '@/lib/agent-retire'
import { DROP_LINE_CAP_PX } from '@/components/Sidebar/row-drag-reorder'
import {
  dropMarkAt,
  gridPicture,
  railActivePicture,
  railPicture,
  readingOrderGap,
  tileMark,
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

describe('sidebar tiles: sizes (the watch rule)', () => {
  it('the collapsed rail at 84px (Glass) and 78px (Terminal), the open grid at 240px', () => {
    expect(railPicture(84)).toBe(63)
    expect(railPicture(78)).toBe(58)
    expect(railPicture(87)).toBe(66)
    expect(railPicture(81)).toBe(61)
    expect(gridPicture(240)).toBe(54)
    expect(gridPicture(400)).toBe(74)
    expect(railActivePicture(87)).toBe(30)
    expect(tileMetrics(66)).toMatchObject({ mark: 14.5, ring: 2, dot: 10.5, rowGap: 10.5, name: 12, nyOut: 4, dotPull: 10 })
    expect(tileMetrics(61)).toMatchObject({ mark: 13, ring: 2, dot: 10, rowGap: 10, name: 12 })
    expect(tileMetrics(74)).toMatchObject({ mark: 16, ring: 2.5, dot: 12, rowGap: 12, name: 13.5 })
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
