// Desktop mode: one window's frame. The title bar (the tab's title and the
// window's buttons), the body slot, and the edges and corners to resize by.
//
//   - Drag by the title bar: the frame follows the pointer by a transform
//     only (no layout, no terminal resize), and on release the new place
//     goes to the shared layout once. Browser pages show a still while it
//     moves and are placed again after.
//   - Resize from an edge or corner: an outline shows the new size while
//     the pointer moves; the window takes it on release, once, so a terminal
//     resizes once and a page's text is never stretched.
//   - A press anywhere in the window brings it forward and focuses it.
//
// Look: Terminal draws a square frame with a hairline and a mono title, the
// focused one with an accent line along the top; Glass draws a tile
// (`data-material="tile"`), the focused one with a deeper shadow
// (`desktop-window.css`).

import { useRef, type ReactNode } from 'react'
import { Maximize2, Minimize2, Minus, X } from 'lucide-react'
import { beginBrowserMotion } from '@/lib/browser-overlay'
import { movedPx, resizedPx, type Px, type ResizeEdge } from '@/lib/desktop-mode/geometry'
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
  front: boolean
  filled: boolean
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
  /** The outline layer to draw a resize preview in. */
  outline: React.RefObject<HTMLDivElement | null>
  children: ReactNode
}

function stylePx(p: Px): React.CSSProperties {
  return { left: p.x, top: p.y, width: p.w, height: p.h }
}

export function DesktopWindowFrame(props: DesktopWindowFrameProps): React.JSX.Element {
  const { id, title, px, area, z, shown, front, filled, closable, groupIndex } = props
  const frameRef = useRef<HTMLDivElement>(null)

  const startDrag = (e: React.PointerEvent<HTMLDivElement>): void => {
    if (e.button !== 0 || (e.target as HTMLElement).closest('button')) return
    const el = frameRef.current
    if (!el) return
    e.preventDefault()
    const start = { ...px }
    const sx = e.clientX
    const sy = e.clientY
    let next = start
    let moving = false
    let release: (() => void) | null = null
    let raf = 0
    const target = e.currentTarget
    target.setPointerCapture(e.pointerId)
    const onMove = (ev: PointerEvent): void => {
      const dx = ev.clientX - sx
      const dy = ev.clientY - sy
      if (!moving && Math.abs(dx) + Math.abs(dy) < DRAG_THRESHOLD_PX) return
      if (!moving) {
        moving = true
        release = beginBrowserMotion('drag')
        el.setAttribute('data-dragging', '')
      }
      next = movedPx(start, dx, dy, area.w, area.h)
      if (!raf) {
        raf = requestAnimationFrame(() => {
          raf = 0
          el.style.transform = `translate3d(${next.x - start.x}px, ${next.y - start.y}px, 0)`
        })
      }
    }
    const onUp = (): void => {
      target.removeEventListener('pointermove', onMove)
      target.removeEventListener('pointerup', onUp)
      target.removeEventListener('pointercancel', onUp)
      if (raf) cancelAnimationFrame(raf)
      if (!moving) return
      // Land in place before React re-renders, so nothing jumps.
      el.style.transform = ''
      el.style.left = `${next.x}px`
      el.style.top = `${next.y}px`
      el.removeAttribute('data-dragging')
      release?.()
      props.onPlace(next, 'move')
    }
    target.addEventListener('pointermove', onMove)
    target.addEventListener('pointerup', onUp)
    target.addEventListener('pointercancel', onUp)
  }

  const startResize = (edge: ResizeEdge) => (e: React.PointerEvent<HTMLDivElement>): void => {
    if (e.button !== 0) return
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
    const target = e.currentTarget
    target.setPointerCapture(e.pointerId)
    Object.assign(outline.style, { display: 'block', left: `${start.x}px`, top: `${start.y}px`, width: `${start.w}px`, height: `${start.h}px` })
    const onMove = (ev: PointerEvent): void => {
      next = resizedPx(start, edge, ev.clientX - sx, ev.clientY - sy, area.w, area.h)
      Object.assign(outline.style, { left: `${next.x}px`, top: `${next.y}px`, width: `${next.w}px`, height: `${next.h}px` })
    }
    const onUp = (): void => {
      target.removeEventListener('pointermove', onMove)
      target.removeEventListener('pointerup', onUp)
      target.removeEventListener('pointercancel', onUp)
      outline.style.display = 'none'
      release()
      if (next.x !== start.x || next.y !== start.y || next.w !== start.w || next.h !== start.h) props.onPlace(next, 'resize')
    }
    target.addEventListener('pointermove', onMove)
    target.addEventListener('pointerup', onUp)
    target.addEventListener('pointercancel', onUp)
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
      data-tab-group-index={groupIndex}
      data-material="tile"
      data-clip=""
      aria-hidden={shown ? undefined : true}
      onPointerDownCapture={props.onFocus}
    >
      <div className="flex flex-shrink-0 items-center gap-2 select-none" data-desktop-titlebar="" onPointerDown={startDrag}>
        <span className="min-w-0 flex-1 truncate" data-desktop-title="">
          {title}
        </span>
        <span className="flex flex-shrink-0 items-center gap-1" data-desktop-controls="">
          <button type="button" aria-label="Minimise" data-desktop-control="min" onClick={props.onMinimise}>
            <Minus size={12} aria-hidden />
          </button>
          <button type="button" aria-label={filled ? 'Restore' : 'Fill the desktop'} data-desktop-control="fill" onClick={props.onToggleFill}>
            {filled ? <Minimize2 size={12} aria-hidden /> : <Maximize2 size={12} aria-hidden />}
          </button>
          {closable ? (
            <button type="button" aria-label="Close" data-desktop-control="close" onClick={props.onClose}>
              <X size={12} aria-hidden />
            </button>
          ) : null}
        </span>
      </div>
      <div className="relative min-h-0 flex-1 overflow-hidden" data-desktop-window-body="">
        {props.children}
      </div>
      {filled ? null : EDGES.map((edge) => <div key={edge} aria-hidden data-desktop-resize={edge} onPointerDown={startResize(edge)} />)}
    </div>
  )
}
