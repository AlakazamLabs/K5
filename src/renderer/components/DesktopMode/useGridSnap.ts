// The Server view's open tile grid on a short window (DesktopSidebarTiles):
// when the tiles can't all fit above the focus bar, their area takes whole
// rows only (no row cut mid-way; the height left over goes to the rows under
// the bar), with a little room under the last whole row for the cue that
// says how many tiles are below. The fade lives in that room only, so it
// never lies over a name.

import { useCallback, useLayoutEffect, useRef, useState } from 'react'

/** The cue's height, and the grid's own foot (its bottom padding: the
 *  tiles-to-picker gap of the full view). */
export const GRID_CUE_PX = 20
export const GRID_FOOT_PX = 10

/** The room under the last whole row: the tiles' row gap, the cue (it
 *  closes the grid), then the grid's own foot before the bar. */
export function gridCueRoom(rowGap: number): number {
  return Math.round(rowGap) + GRID_CUE_PX + GRID_FOOT_PX
}
/** The room at the open grid's own row gap at the default width (1px). */
export const GRID_CUE_ROOM_PX = gridCueRoom(1)

/** The area's height for `available` px: as many whole rows as fit (at
 *  least one) and the cue's room; null when every row fits. */
export function snapGridHeight(available: number, natural: number, padTop: number, rowHeight: number, rowGap: number, room = GRID_CUE_ROOM_PX): number | null {
  if (natural <= available + 0.5) return null
  const rows = Math.max(1, Math.floor((available - padTop - room + rowGap) / (rowHeight + rowGap)))
  return padTop + rows * rowHeight + (rows - 1) * rowGap + room
}

/** How many cells end below the visible part (the cue's count). */
export function hiddenTileCount(cellBottoms: readonly number[], visibleBottom: number): number {
  return cellBottoms.filter((b) => b > visibleBottom + 0.5).length
}

export type HiddenMark = 'needs-you' | 'failed' | 'unread' | null

/** The strongest mark among the hidden tiles: needs-you, then a failed
 *  turn, then unread. */
export function strongestHiddenMark(tiles: ReadonlyArray<{ status: string | null; unread: boolean }>): HiddenMark {
  if (tiles.some((t) => t.status === 'needs-you')) return 'needs-you'
  if (tiles.some((t) => t.status === 'failed')) return 'failed'
  if (tiles.some((t) => t.unread)) return 'unread'
  return null
}

/** How many hidden tiles carry `mark`. */
export function hiddenMarkCount(tiles: ReadonlyArray<{ status: string | null; unread: boolean }>, mark: HiddenMark): number {
  if (mark === 'needs-you') return tiles.filter((t) => t.status === 'needs-you').length
  if (mark === 'failed') return tiles.filter((t) => t.status === 'failed').length
  if (mark === 'unread') return tiles.filter((t) => t.unread).length
  return 0
}

/** The cue's words (its tip and accessible name): the count, and what its
 *  dot means. */
export function gridCueLabel(hidden: number, mark: HiddenMark, marked: number): string {
  const base = `Show ${hidden} more ${hidden === 1 ? 'tile' : 'tiles'}`
  if (!mark || marked <= 0) return base
  if (mark === 'needs-you') return `${base}, ${marked} ${marked === 1 ? 'needs' : 'need'} you`
  if (mark === 'failed') return `${base}, ${marked} with ${marked === 1 ? 'an error' : 'errors'}`
  return `${base}, ${marked} unread`
}

export interface GridSnap {
  /** Tiles below the visible rows (0: no cue). */
  hidden: number
  /** The strongest mark among them, and how many carry it. */
  mark: HiddenMark
  marked: number
  /** The room under the last whole row (the cue and the grid's foot). */
  room: number
  /** The area keeps whole rows now (the tiles scroll). */
  snapped: boolean
  /** Scroll the area on by its visible rows. */
  more: () => void
}

/** Keeps `area` (the grid's frame, `[data-dsl-grid-scroll]`) to whole rows
 *  while it has to scroll, and counts the tiles below. `watch` re-measures
 *  when the tiles change. */
export function useGridSnap(area: React.RefObject<HTMLElement | null>, column: React.RefObject<HTMLElement | null>, watch: unknown): GridSnap {
  const [state, setState] = useState<{ hidden: number; mark: HiddenMark; marked: number; room: number; snapped: boolean }>({ hidden: 0, mark: null, marked: 0, room: GRID_CUE_ROOM_PX, snapped: false })
  const snappedRef = useRef(false)
  const roomRef = useRef(GRID_CUE_ROOM_PX)
  const parts = useCallback(() => {
    const el = area.current
    const scroller = el?.querySelector<HTMLElement>('[data-scroll-edges-list]') ?? null
    const grid = el?.querySelector<HTMLElement>('[data-desktop-sidebar-grid]') ?? null
    return { el, scroller, grid }
  }, [area])

  const count = useCallback(() => {
    const { scroller, grid } = parts()
    if (!scroller || !grid) return
    const bottom = scroller.getBoundingClientRect().bottom - roomRef.current
    const cells = Array.from(grid.querySelectorAll<HTMLElement>('[data-dsl-grid-cell]'))
    const below = cells.filter((c) => c.getBoundingClientRect().bottom > bottom + 0.5)
    const hidden = scroller.scrollHeight > scroller.clientHeight + 0.5 ? hiddenTileCount(cells.map((c) => c.getBoundingClientRect().bottom), bottom) : 0
    const facts = below.map((c) => ({ status: c.querySelector('[data-tile-status]')?.getAttribute('data-tile-status') ?? null, unread: !!c.querySelector('[data-tile-unread="unread"]') }))
    const mark = hidden ? strongestHiddenMark(facts) : null
    const marked = hiddenMarkCount(facts, mark)
    const room = roomRef.current
    const snapped = snappedRef.current
    setState((s) => (s.hidden === hidden && s.mark === mark && s.marked === marked && s.room === room && s.snapped === snapped ? s : { hidden, mark, marked, room, snapped }))
  }, [parts])

  const measure = useCallback(() => {
    const { el, scroller, grid } = parts()
    if (!el || !scroller || !grid) return
    el.style.maxHeight = ''
    const available = el.clientHeight
    const cells = Array.from(grid.querySelectorAll<HTMLElement>('[data-dsl-grid-cell]'))
    const first = cells[0]
    if (!first) return
    const gridTop = grid.getBoundingClientRect().top
    const r0 = first.getBoundingClientRect()
    const next = cells.find((c) => c.getBoundingClientRect().top > r0.top + 0.5)
    const rowHeight = r0.height
    const rowGap = next ? next.getBoundingClientRect().top - r0.top - rowHeight : 0
    roomRef.current = gridCueRoom(rowGap)
    const snapped = snapGridHeight(available, grid.offsetHeight, r0.top - gridTop, rowHeight, rowGap, roomRef.current)
    snappedRef.current = snapped !== null
    if (snapped !== null) el.style.maxHeight = `${snapped}px`
    count()
  }, [parts, count])

  useLayoutEffect(() => {
    measure()
    const { scroller } = parts()
    const col = column.current
    if (typeof ResizeObserver === 'undefined' || !col) return
    const ro = new ResizeObserver(() => measure())
    ro.observe(col)
    scroller?.addEventListener('scroll', count, { passive: true })
    return () => {
      ro.disconnect()
      scroller?.removeEventListener('scroll', count)
    }
  }, [measure, count, parts, column, watch])

  // On by the visible rows; keyboard focus moves to the first tile it
  // brings up (the cue may go once nothing is below).
  const more = useCallback(() => {
    const { scroller, grid } = parts()
    if (!scroller || !grid) return
    const bottom = scroller.getBoundingClientRect().bottom - roomRef.current
    const first = Array.from(grid.querySelectorAll<HTMLElement>('[data-dsl-grid-cell]')).find((c) => c.getBoundingClientRect().bottom > bottom + 0.5)
    first?.querySelector<HTMLElement>('[data-sidebar-tile]')?.focus({ preventScroll: true })
    scroller.scrollBy({ top: Math.max(1, scroller.clientHeight - roomRef.current), behavior: 'smooth' })
  }, [parts])

  return { ...state, more }
}
