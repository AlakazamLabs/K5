// The grab zone between a column and what is beside it: the sidebar's
// resize edge and the drawers' (one piece, so they can't drift apart). It is
// the gap between the two tiles plus GAP_EDGE_REACH_PX into each of them;
// with no gap (Terminal) it is centred on the shared border. The hover line
// sits in the middle of the gap, or on the border; Glass draws its short
// pill there (the `data-resize-edge` look).
//
// The column clips what lies outside it (the nav tile scrolls, a drawer
// clips its slide), so the zone isn't drawn inside the column: Layout's row
// holds a layer (GapEdgeLayer), and the zone is placed in it from the
// column's box. Without that layer (a drawer inside a Desktop window, a test
// of the handle alone) the zone is the old strip inside the column's edge.
//
// A Browser page beside the column is a native view; on macOS a press over
// it goes to the page unless K2 has that spot in the page's `minus`. The
// zone's part over a page is put there (`setPageStrip`), while the column is
// open and not moving: closed or mid-slide, no strip, so a page never keeps
// a dead strip. On Windows and Linux the page is drawn above K2, so there
// only the part in the gap can be grabbed.

import { createContext, useContext, useLayoutEffect, useRef, useState, useId } from 'react'
import { createPortal } from 'react-dom'
import { measuredScale } from '@/lib/app-zoom'
import { setPageStrip } from '@/lib/page-layers'
import { DESKTOP_WINDOW_MOVED } from '@/lib/desktop-mode/window-moved'

/** How far the zone reaches into each tile beside the gap (CSS px). */
export const GAP_EDGE_REACH_PX = 4

const LayerContext = createContext<HTMLElement | null>(null)

/** Layout's row provides the layer the zones are placed in. */
export const GapEdgeLayer = LayerContext.Provider

/** The zone, in the layer's CSS px. */
export interface GapEdgeBox {
  left: number
  top: number
  width: number
  height: number
}

/**
 * Where the zone goes: `column` and `layer` as measured (getBoundingClientRect,
 * `scale` px per CSS px), `gap` the row's gap in CSS px. `side` is the
 * column's edge the zone is on.
 */
export function gapEdgeBox(column: DOMRect | GapEdgeBox, layer: DOMRect | GapEdgeBox, gap: number, side: 'left' | 'right', scale = 1): GapEdgeBox {
  const s = scale > 0 ? scale : 1
  const g = Math.max(0, gap)
  const edge = ((side === 'right' ? column.left + column.width : column.left) - layer.left) / s
  return {
    left: side === 'right' ? edge - GAP_EDGE_REACH_PX : edge - g - GAP_EDGE_REACH_PX,
    top: (column.top - layer.top) / s,
    width: g + 2 * GAP_EDGE_REACH_PX,
    height: column.height / s,
  }
}

function rowGap(layer: HTMLElement): number {
  const row = layer.parentElement
  if (!row) return 0
  const v = parseFloat(getComputedStyle(row).columnGap)
  return Number.isFinite(v) ? v : 0
}

function moving(el: Element): boolean {
  const anims = typeof el.getAnimations === 'function' ? el.getAnimations() : []
  return anims.some((a) => a.playState === 'running')
}

export function GapEdge({
  column,
  side,
  onMouseDown,
  onDoubleClick,
}: {
  /** The column's box: the closest ancestor matching this selector. */
  column: string
  /** The column's edge the zone is on. */
  side: 'left' | 'right'
  onMouseDown: (e: React.MouseEvent) => void
  onDoubleClick?: () => void
}): React.JSX.Element {
  const layer = useContext(LayerContext)
  const anchorRef = useRef<HTMLSpanElement>(null)
  const zoneRef = useRef<HTMLDivElement>(null)
  const [box, setBox] = useState<GapEdgeBox | null>(null)
  // No column of that kind around it (a drawer inside a Desktop window): inline.
  const [noColumn, setNoColumn] = useState(false)
  const stripId = `gap-edge:${useId()}`

  useLayoutEffect(() => {
    if (!layer) return
    const col = anchorRef.current?.closest(column) as HTMLElement | null
    setNoColumn(!col)
    if (!col) return
    let queued = false
    let gone = false
    const measure = (): void => {
      queued = false
      if (gone) return
      const next = gapEdgeBox(col.getBoundingClientRect(), layer.getBoundingClientRect(), rowGap(layer), side, measuredScale())
      setBox((b) => (b && b.left === next.left && b.top === next.top && b.width === next.width && b.height === next.height ? b : next))
      const zone = zoneRef.current
      setPageStrip(stripId, zone && !moving(col) ? zone.getBoundingClientRect() : null)
    }
    // Once a frame, however many changes.
    const soon = (): void => {
      if (queued) return
      queued = true
      if (typeof requestAnimationFrame === 'function') requestAnimationFrame(measure)
      else setTimeout(measure, 16)
    }
    measure()
    const ro = typeof ResizeObserver === 'function' ? new ResizeObserver(soon) : null
    ro?.observe(col)
    ro?.observe(layer)
    window.addEventListener('resize', soon)
    // The column moved without resizing (the sidebar pushed a drawer), or a
    // motion settled (sidebar-moves-pages).
    window.addEventListener(DESKTOP_WINDOW_MOVED, soon)
    col.addEventListener('transitionend', soon)
    col.addEventListener('transitioncancel', soon)
    return () => {
      ro?.disconnect()
      window.removeEventListener('resize', soon)
      window.removeEventListener(DESKTOP_WINDOW_MOVED, soon)
      col.removeEventListener('transitionend', soon)
      col.removeEventListener('transitioncancel', soon)
      gone = true // a measure still queued does nothing now
      setPageStrip(stripId, null)
    }
  }, [layer, column, side, stripId])

  // The page's strip follows the zone once it is drawn where `box` says.
  useLayoutEffect(() => {
    if (!layer || !box) return
    const col = anchorRef.current?.closest(column)
    const zone = zoneRef.current
    setPageStrip(stripId, zone && col && !moving(col) ? zone.getBoundingClientRect() : null)
  }, [layer, box, column, stripId])

  const line = (
    <span
      aria-hidden="true"
      data-resize-edge-line=""
      className="pointer-events-none absolute inset-y-0 left-1/2 w-0.5 -translate-x-1/2 bg-[var(--color-accent)] opacity-0 transition-opacity duration-150 group-hover:opacity-100 [[data-style=glass]_&]:hidden"
    />
  )

  if (!layer || noColumn) {
    // The old strip, inside the column's edge.
    return (
      <div
        data-resize-edge=""
        className={`group no-drag absolute top-0 bottom-0 w-1 cursor-col-resize z-10 ${side === 'left' ? 'left-0' : 'right-0'}`}
        onMouseDown={onMouseDown}
        onDoubleClick={onDoubleClick}
      >
        {line}
      </div>
    )
  }
  return (
    <>
      <span ref={anchorRef} hidden data-gap-edge-anchor="" />
      {box &&
        createPortal(
          <div
            ref={zoneRef}
            data-resize-edge=""
            data-gap-edge={side}
            className="group no-drag pointer-events-auto absolute cursor-col-resize z-30"
            style={{ left: box.left, top: box.top, width: box.width, height: box.height }}
            onMouseDown={onMouseDown}
            onDoubleClick={onDoubleClick}
          >
            {line}
          </div>,
          layer,
        )}
    </>
  )
}
