// Desktop mode: one window's frame. The title bar (the tab's title and the
// window's buttons), the body slot, and the edges and corners to resize by.
//
//   - Drag by the title bar: the frame follows the pointer by a transform
//     only (no layout, no terminal resize), and on release the new place
//     goes to the shared layout once. Browser pages show a still while it
//     moves and are placed again after.
//   - Snap: dragged to the work area's left or right edge (a half), a corner
//     (a quarter) or the top (the whole desktop), an outline shows the slot
//     and the window takes it on release. A snapped window dragged away
//     goes back to its own size under the pointer. A double-click on the
//     title fills the desktop, or puts it back.
//   - Resize from an edge or corner: an outline shows the new size while
//     the pointer moves; the window takes it on release, once, so a terminal
//     resizes once and a page's text is never stretched.
//   - A press anywhere in the window brings it forward and focuses it.
//   - A drag or a resize always ends: on release, on cancel (both heard on
//     the app window, so a failed pointer capture can't strand it), when the
//     pointer capture goes away, or when the window goes away, is hidden or
//     fills mid-gesture (then nothing is placed). Each end releases the browser pages and hides the
//     outline, once.
//   - Narrow (`fixed`): the window fills the area as a tab, so it has no
//     drag, no edges, no Fill button and no double-click fill: nothing it
//     does writes a place or a slot. Going narrow mid-gesture ends it at
//     once, before paint, and a release after that commits nothing.
//
// Look: Terminal draws a square frame with a hairline and a mono title, the
// focused one with an accent line along the top; Glass draws a tile
// (`data-material="tile"`), the focused one with a deeper shadow
// (`desktop-window.css`).

import { useEffect, useLayoutEffect, useRef, type ReactNode } from 'react'
import { Maximize2, Minimize2, Minus, X } from 'lucide-react'
import { beginBrowserMotion } from '@/lib/browser-overlay'
import { movedPx, pxToRect, rectPx, resizedPx, slotPx, type Px, type ResizeEdge } from '@/lib/desktop-mode/geometry'
import { snapZoneAt } from '@/lib/desktop-mode/snap'
import type { DesktopSlot } from '@/lib/desktop-mode/types'
import './desktop-window.css'

const EDGES: ResizeEdge[] = ['n', 's', 'e', 'w', 'ne', 'nw', 'se', 'sw']
const DRAG_THRESHOLD_PX = 3

export interface DesktopWindowFrameProps {
  id: string
  title: string
  /** Where it is drawn now. */
  px: Px
  /** The work area's size (for clamping a drag or a resize). */
  area: { w: number; h: number }
  z: number
  /** Drawn at all (placed and not minimised). */
  shown: boolean
  /** Can't be seen (not drawn, or wholly behind a window above): `inert`, so
   *  nothing in it takes focus, by Tab or by code, until it can be seen. */
  inert: boolean
  /** Its own (free) size, for un-snapping by a drag. */
  freePx: Px
  /** In a slot now (snapped or filled). */
  slotted: boolean
  front: boolean
  filled: boolean
  /** Narrow (the windows are tabs, the front one fills the area): it can't
   *  be moved or resized, so the shared layout keeps its real place. */
  fixed?: boolean
  /** The tab can be closed from its window (not the pinned tabs). */
  closable: boolean
  /** The column that holds the tab (`data-tab-group-index`, as in Tabs). */
  groupIndex: number
  onFocus: () => void
  onMinimise: () => void
  onToggleFill: () => void
  onClose: () => void
  /** A drag or a resize ended at `next` (pixels in the work area). */
  onPlace: (next: Px, moved: 'move' | 'resize') => void
  /** A drag ended over a snap zone. */
  onSnap: (slot: DesktopSlot) => void
  /** The outline layer to draw a resize preview in. */
  outline: React.RefObject<HTMLDivElement | null>
  children: ReactNode
}

function stylePx(p: Px): React.CSSProperties {
  return { left: p.x, top: p.y, width: p.w, height: p.h }
}

export function DesktopWindowFrame(props: DesktopWindowFrameProps): React.JSX.Element {
  const { id, title, px, area, z, shown, inert, front, filled, closable, groupIndex } = props
  const frameRef = useRef<HTMLDivElement>(null)
  // What React draws now and whether it is narrow, for a gesture's end: it
  // runs later than the render that started it.
  const pxRef = useRef(px)
  pxRef.current = px
  const fixedRef = useRef(!!props.fixed)
  fixedRef.current = !!props.fixed
  // The gesture under way (a drag or a resize): its end, without placing.
  // Run when the window goes away mid-gesture, so the browser pages are
  // never left frozen and the outline never stays on screen.
  const endRef = useRef<(() => void) | null>(null)
  useEffect(() => () => endRef.current?.(), [])
  // Hidden, filled or narrow mid-gesture (a hotkey, another client, the
  // window resized): the gesture ends without placing (a filled window has
  // no edges left to resize by), before paint.
  useLayoutEffect(() => {
    if (!shown || filled || props.fixed) endRef.current?.()
  }, [shown, filled, props.fixed])

  /** Follow the gesture on the whole app window (so it still follows and
   *  ends when `target` couldn't capture the pointer) until a release, a
   *  cancel or the capture going away from `target` (the app window lost
   *  focus). `finish` runs once. */
  const track = (target: HTMLElement, pointerId: number, onMove: (ev: PointerEvent) => void, finish: (place: boolean) => void): void => {
    endRef.current?.()
    let done = false
    const end = (place: boolean): void => {
      if (done) return
      done = true
      window.removeEventListener('pointermove', onMove)
      window.removeEventListener('pointerup', onUp)
      window.removeEventListener('pointercancel', onUp)
      target.removeEventListener('lostpointercapture', onUp)
      if (endRef.current === stop) endRef.current = null
      finish(place)
    }
    const onUp = (): void => end(true)
    const stop = (): void => end(false)
    endRef.current = stop
    try {
      target.setPointerCapture(pointerId)
    } catch {
      /* no capture (a pointer already gone): the app window still sees the moves and the release */
    }
    window.addEventListener('pointermove', onMove)
    window.addEventListener('pointerup', onUp)
    window.addEventListener('pointercancel', onUp)
    target.addEventListener('lostpointercapture', onUp)
  }

  const startDrag = (e: React.PointerEvent<HTMLDivElement>): void => {
    if (props.fixed || e.button !== 0 || (e.target as HTMLElement).closest('button')) return
    const el = frameRef.current
    if (!el) return
    e.preventDefault()
    let start = { ...px }
    const sx = e.clientX
    const sy = e.clientY
    const areaBox = el.parentElement?.getBoundingClientRect() ?? { left: 0, top: 0 }
    const outline = props.outline.current
    let next = start
    let zone: DesktopSlot | null = null
    let moving = false
    let release: (() => void) | null = null
    let raf = 0
    const onMove = (ev: PointerEvent): void => {
      const dx = ev.clientX - sx
      const dy = ev.clientY - sy
      if (!moving && Math.abs(dx) + Math.abs(dy) < DRAG_THRESHOLD_PX) return
      if (!moving) {
        moving = true
        release = beginBrowserMotion('drag')
        el.setAttribute('data-dragging', '')
        if (props.slotted) {
          // Back to its own size, the pointer at the same spot along the title.
          const along = (sx - areaBox.left - px.x) / Math.max(1, px.w)
          start = { x: Math.round(sx - areaBox.left - along * props.freePx.w), y: px.y, w: props.freePx.w, h: props.freePx.h }
          Object.assign(el.style, { left: `${start.x}px`, top: `${start.y}px`, width: `${start.w}px`, height: `${start.h}px` })
        }
      }
      next = movedPx(start, ev.clientX - sx, ev.clientY - sy, area.w, area.h)
      zone = snapZoneAt(ev.clientX - areaBox.left, ev.clientY - areaBox.top, area.w, area.h)
      if (outline) {
        if (zone) {
          const z = slotPx(zone, area.w, area.h)
          Object.assign(outline.style, { display: 'block', left: `${z.x}px`, top: `${z.y}px`, width: `${z.w}px`, height: `${z.h}px` })
        } else outline.style.display = 'none'
      }
      if (!raf) {
        raf = requestAnimationFrame(() => {
          raf = 0
          el.style.transform = `translate3d(${next.x - start.x}px, ${next.y - start.y}px, 0)`
        })
      }
    }
    track(e.currentTarget, e.pointerId, onMove, (place) => {
      if (raf) cancelAnimationFrame(raf)
      raf = 0
      if (!moving) return
      if (outline) outline.style.display = 'none'
      el.style.transform = ''
      el.removeAttribute('data-dragging')
      release?.()
      if (!place || zone || fixedRef.current) {
        // Back to what React draws now (never this gesture's stale start);
        // a slot's place follows from the layout. Narrow: nothing commits.
        const now = pxRef.current
        Object.assign(el.style, { left: `${now.x}px`, top: `${now.y}px`, width: `${now.w}px`, height: `${now.h}px` })
        if (place && zone && !fixedRef.current) props.onSnap(zone)
        return
      }
      // Land in place before React re-renders, so nothing jumps: where the
      // layout will draw it (clamped into the area), not the raw dragged box.
      const landed = area.w > 0 && area.h > 0 ? rectPx(pxToRect(next, area.w, area.h), area.w, area.h) : next
      Object.assign(el.style, { left: `${landed.x}px`, top: `${landed.y}px`, width: `${landed.w}px`, height: `${landed.h}px` })
      props.onPlace(next, 'move')
    })
  }

  const startResize = (edge: ResizeEdge) => (e: React.PointerEvent<HTMLDivElement>): void => {
    if (props.fixed || e.button !== 0) return
    const outline = props.outline.current
    if (!outline) return
    e.preventDefault()
    e.stopPropagation()
    props.onFocus()
    const start = { ...px }
    const sx = e.clientX
    const sy = e.clientY
    let next = start
    const release = beginBrowserMotion('drag')
    Object.assign(outline.style, { display: 'block', left: `${start.x}px`, top: `${start.y}px`, width: `${start.w}px`, height: `${start.h}px` })
    const onMove = (ev: PointerEvent): void => {
      next = resizedPx(start, edge, ev.clientX - sx, ev.clientY - sy, area.w, area.h)
      Object.assign(outline.style, { left: `${next.x}px`, top: `${next.y}px`, width: `${next.w}px`, height: `${next.h}px` })
    }
    track(e.currentTarget, e.pointerId, onMove, (place) => {
      outline.style.display = 'none'
      release()
      if (place && !fixedRef.current && (next.x !== start.x || next.y !== start.y || next.w !== start.w || next.h !== start.h)) props.onPlace(next, 'resize')
    })
  }

  return (
    <div
      ref={frameRef}
      role="group"
      aria-label={title || 'Window'}
      className="absolute flex flex-col overflow-hidden"
      style={{ ...stylePx(px), zIndex: z, display: shown ? undefined : 'none' }}
      data-desktop-window={id}
      data-front={front ? '' : undefined}
      data-filled={filled ? '' : undefined}
      data-material="tile"
      data-clip=""
      inert={inert}
      aria-hidden={inert ? true : undefined}
      onPointerDownCapture={props.onFocus}
    >
      <div
        className="flex flex-shrink-0 items-center gap-2 select-none"
        data-desktop-titlebar=""
        onPointerDown={startDrag}
        onDoubleClick={(e) => {
          if (!props.fixed && !(e.target as HTMLElement).closest('button')) props.onToggleFill()
        }}
      >
        <span className="min-w-0 flex-1 truncate" data-desktop-title="">
          {title}
        </span>
        <span className="flex flex-shrink-0 items-center gap-1" data-desktop-controls="">
          <button type="button" aria-label="Minimise" data-desktop-control="min" onClick={props.onMinimise}>
            <Minus size={12} aria-hidden />
          </button>
          {props.fixed ? null : (
            <button type="button" aria-label={filled ? 'Restore' : 'Fill the desktop'} data-desktop-control="fill" onClick={props.onToggleFill}>
              {filled ? <Minimize2 size={12} aria-hidden /> : <Maximize2 size={12} aria-hidden />}
            </button>
          )}
          {closable ? (
            <button type="button" aria-label="Close" data-desktop-control="close" onClick={props.onClose}>
              <X size={12} aria-hidden />
            </button>
          ) : null}
        </span>
      </div>
      {/* The column's index sits on the body, as on a Tabs column's body
          holder, for what finds a pane's column (the Thread reveal, dialog
          keys). Not on the frame: Glass styles every column as a tile in the
          flow (position: relative), which would pull a window off its place. */}
      <div className="relative min-h-0 flex-1 overflow-hidden" data-desktop-window-body="" data-tab-group-index={groupIndex}>
        {props.children}
      </div>
      {filled || props.fixed ? null : EDGES.map((edge) => <div key={edge} aria-hidden data-desktop-resize={edge} onPointerDown={startResize(edge)} />)}
    </div>
  )
}
