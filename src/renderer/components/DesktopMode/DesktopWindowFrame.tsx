// Desktop mode: one window's frame. The title bar (the tab's title and the
// window's buttons), the body slot, and the edges and corners to resize by.
//
//   - Drag by the title bar: the frame follows the pointer by a transform
//     only (no layout, no terminal resize), and on release the new place
//     goes to the shared layout once. Browser pages show a still while it
//     moves and are placed again after. A page on screen is a native view
//     that can't move with the DOM. Pictures of the desktop's pages are
//     taken ahead (the pointer over a title bar, and the press: no freeze,
//     no hide). Past the threshold, only the pages the window can reach
//     freeze (everywhere it has been, and a margin ahead), and the window
//     holds still while its own page, or a page it would move onto, is
//     still on screen, then catches up with the pointer in one step: never
//     a hole where a page was. A page that doesn't go within
//     `PAGE_HOLD_MS` no longer holds it.
//   - Snap: dragged to the work area's left or right edge (a half), a corner
//     (a quarter) or the top (the whole desktop), an outline shows the slot
//     and the window takes it on release. A snapped window dragged away
//     goes back to its own size under the pointer. A double-click on the
//     title fills the desktop, or puts it back.
//   - Resize from an edge or corner: an outline shows the new size while
//     the pointer moves; the window takes it on release, once, so a terminal
//     resizes once and a page's text is never stretched.
//   - A press anywhere in the window brings it forward and focuses it.
//   - A drag or a resize always ends: on release, on cancel or when the app
//     window loses focus (all heard on the app window, so a failed pointer
//     capture can't strand it), when the pointer capture goes away, or when
//     the window goes away, is hidden or
//     fills mid-gesture (then nothing is placed). Each end releases the
//     browser pages and hides the outline, once, even when placing throws,
//     and lets go of the pictures taken ahead that the drag never used.
//   - Boxes for the pages (the work area, the window, the reach) are as
//     measured (getBoundingClientRect), so under the app zoom a window's
//     place in the work area is scaled by `boxScale()` first.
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
import { claimBrowserOverlay, rectsOverlap, type OverlayHandle, type OverlayRect } from '@/lib/browser-overlay'
import { appZoom, boxScale } from '@/lib/app-zoom'
import { BROWSER_PREFETCH, BROWSER_PREFETCH_DROP } from '@/components/BrowserPane/stillCache'
import { movedPx, pxToRect, rectPx, resizedPx, slotPx, type Px, type ResizeEdge } from '@/lib/desktop-mode/geometry'
import { snapZoneAt } from '@/lib/desktop-mode/snap'
import type { DesktopSlot } from '@/lib/desktop-mode/types'
import './desktop-window.css'

const EDGES: ResizeEdge[] = ['n', 's', 'e', 'w', 'ne', 'nw', 'se', 'sw']
const DRAG_THRESHOLD_PX = 3
/** A Browser page still on screen (`BrowserPane` marks its dock). */
const LIVE_PAGE = '[data-browser-live]'
/** The longest one page holds a drag after it was frozen: well past the
 *  freeze budget, so a slow fallback hide still lands first. */
export const PAGE_HOLD_MS = 600
/** How far ahead of a moving window pages freeze, at the least; a fast
 *  pointer reaches further (what it covers in `REACH_AHEAD_MS`). */
const REACH_AHEAD_PX = 120
const REACH_AHEAD_MS = 250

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

function boxOf(el: Element): OverlayRect {
  const r = el.getBoundingClientRect()
  return { x: r.left, y: r.top, width: r.width, height: r.height }
}

function union(a: OverlayRect | null, b: OverlayRect): OverlayRect {
  if (!a) return b
  const x = Math.min(a.x, b.x)
  const y = Math.min(a.y, b.y)
  return { x, y, width: Math.max(a.x + a.width, b.x + b.width) - x, height: Math.max(a.y + a.height, b.y + b.height) - y }
}

/** `b` grown by `m`, inside `within`. */
function ahead(b: OverlayRect, m: number, within: OverlayRect): OverlayRect {
  const x = Math.max(within.x, b.x - m)
  const y = Math.max(within.y, b.y - m)
  return {
    x,
    y,
    width: Math.max(0, Math.min(within.x + within.width, b.x + b.width + m) - x),
    height: Math.max(0, Math.min(within.y + within.height, b.y + b.height + m) - y),
  }
}

/** Ask the desktop's pages for a picture ahead of a drag (no freeze, no
 *  hide), or let those pictures go. */
function warmPages(el: HTMLElement | null, type: string): void {
  for (const dock of el?.parentElement?.querySelectorAll(LIVE_PAGE) ?? []) dock.dispatchEvent(new Event(type))
}

/** The pages a moving window can reach freeze: a claim over everywhere it
 *  has been and a margin ahead, inside the work area (it never shrinks, so
 *  no page flips back to live mid-gesture). */
function reachClaim(work: OverlayRect, scale = 1) {
  let handle: OverlayHandle | null = null
  let area: OverlayRect | null = null
  // Each frozen page: when, and where its native view is (its box then).
  const frozen = new Map<Element, { at: number; box: OverlayRect }>()
  const live = (now: number): Array<[Element, OverlayRect]> => {
    const out: Array<[Element, OverlayRect]> = []
    for (const page of document.querySelectorAll(LIVE_PAGE)) {
      const f = frozen.get(page)
      if (f && now - f.at < PAGE_HOLD_MS) out.push([page, f.box])
    }
    return out
  }
  return {
    /** Freeze what `box` reaches, `margin` around it (at least the least;
     *  CSS px, times `scale` into measured px). */
    reach(box: OverlayRect, now: number, margin = REACH_AHEAD_PX): void {
      const grown = union(area, ahead(box, Math.max(REACH_AHEAD_PX, margin) * scale, work))
      area = grown
      if (handle) handle.update(grown)
      else handle = claimBrowserOverlay({ kind: 'drag', area: grown })
      for (const page of document.querySelectorAll(LIVE_PAGE)) {
        if (frozen.has(page)) continue
        const b = boxOf(page)
        if (rectsOverlap(b, grown)) frozen.set(page, { at: now, box: b })
      }
    },
    /** A page frozen for this gesture still on screen: one in `win` (its
     *  native view stays where the window was), or one under `box`. */
    blocked(win: HTMLElement | null, box: OverlayRect, now: number): boolean {
      return live(now).some(([page, b]) => (win !== null && win.contains(page)) || rectsOverlap(b, box))
    },
    release(): void {
      handle?.release()
      handle = null
    },
  }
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
  // A drag let go while a page was still on screen where the window lands:
  // it lands once that page is gone. No new gesture starts meanwhile.
  const landingRef = useRef(false)
  useEffect(() => () => endRef.current?.(), [])
  // Hidden, filled or narrow mid-gesture (a hotkey, another client, the
  // window resized): the gesture ends without placing (a filled window has
  // no edges left to resize by), before paint.
  useLayoutEffect(() => {
    if (!shown || filled || props.fixed) endRef.current?.()
  }, [shown, filled, props.fixed])

  /** Follow the gesture on the whole app window (so it still follows and
   *  ends when `target` couldn't capture the pointer) until a release, a
   *  cancel, the capture going away from `target` or the app window losing
   *  focus. `finish` runs once. */
  const track = (target: HTMLElement, pointerId: number, onMove: (ev: PointerEvent) => void, finish: (place: boolean) => void): void => {
    endRef.current?.()
    let done = false
    const end = (place: boolean): void => {
      if (done) return
      done = true
      window.removeEventListener('pointermove', onMove)
      window.removeEventListener('pointerup', onUp)
      window.removeEventListener('pointercancel', onUp)
      window.removeEventListener('blur', onUp)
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
    // The app window losing focus mid-gesture (a failed capture sends no
    // lostpointercapture): the release may never come to it.
    window.addEventListener('blur', onUp)
    target.addEventListener('lostpointercapture', onUp)
  }

  const startDrag = (e: React.PointerEvent<HTMLDivElement>): void => {
    if (props.fixed || landingRef.current || e.button !== 0 || (e.target as HTMLElement).closest('button')) return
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
    // Pictures ahead, in case a drag follows. Nothing freezes or hides on
    // a press: a click to focus leaves every page as it is.
    warmPages(el, BROWSER_PREFETCH)
    // The work area as measured; a place in it (CSS px) to measured px.
    const scale = boxScale()
    const work: OverlayRect = el.parentElement ? boxOf(el.parentElement) : { x: 0, y: 0, width: area.w, height: area.h }
    let claim: ReturnType<typeof reachClaim> | null = null
    // Un-snapped to its own size, not drawn yet.
    let resized = false
    let raf = 0
    // The pointer's speed (px per ms, easing off), for how far ahead pages
    // freeze: a fast flick must not outrun the pages' hides.
    let speed = 0
    let last = { x: sx, y: sy, t: performance.now() }
    // The pointer moves in window px: the margin in CSS px.
    const margin = (): number => (speed * REACH_AHEAD_MS) / appZoom()
    const boxAt = (p: Px): OverlayRect => ({ x: work.x + p.x * scale, y: work.y + p.y * scale, width: p.w * scale, height: p.h * scale })
    /** The snap outline, once the pages under it are off screen (drawn over
     *  a page still there, it would not show). */
    const drawOutline = (now: number): boolean => {
      if (!outline) return true
      if (!zone) {
        outline.style.display = 'none'
        return true
      }
      const z = slotPx(zone, area.w, area.h)
      if (claim?.blocked(null, boxAt(z), now)) return false
      Object.assign(outline.style, { display: 'block', left: `${z.x}px`, top: `${z.y}px`, width: `${z.w}px`, height: `${z.h}px` })
      return true
    }
    const paint = (): void => {
      raf = 0
      const now = performance.now()
      const box = boxAt(next)
      claim?.reach(box, now, margin())
      const outlined = drawOutline(now)
      // A page still on screen where the window is going (or its own,
      // left behind): moving now would show its hole.
      if (claim?.blocked(el, box, now)) {
        raf = requestAnimationFrame(paint)
        return
      }
      if (!outlined) raf = requestAnimationFrame(paint)
      if (resized) {
        resized = false
        Object.assign(el.style, { left: `${start.x}px`, top: `${start.y}px`, width: `${start.w}px`, height: `${start.h}px` })
      }
      el.style.transform = `translate3d(${next.x - start.x}px, ${next.y - start.y}px, 0)`
    }
    const onMove = (ev: PointerEvent): void => {
      const dx = ev.clientX - sx
      const dy = ev.clientY - sy
      if (!moving && Math.abs(dx) + Math.abs(dy) < DRAG_THRESHOLD_PX) return
      if (!moving) {
        moving = true
        el.setAttribute('data-dragging', '')
        claim = reachClaim(work, scale)
        claim.reach(boxAt(px), performance.now())
        if (props.slotted) {
          // Back to its own size, the pointer at the same spot along the title.
          const along = (sx - areaBox.left - px.x) / Math.max(1, px.w)
          start = { x: Math.round(sx - areaBox.left - along * props.freePx.w), y: px.y, w: props.freePx.w, h: props.freePx.h }
          resized = true
        }
      }
      const now = performance.now()
      // At most one move per 8 ms counts (moves can arrive in a burst).
      const dt = Math.max(8, now - last.t)
      speed = Math.max(Math.hypot(ev.clientX - last.x, ev.clientY - last.y) / dt, speed * 0.85)
      last = { x: ev.clientX, y: ev.clientY, t: now }
      next = movedPx(start, ev.clientX - sx, ev.clientY - sy, area.w, area.h)
      zone = snapZoneAt(ev.clientX - areaBox.left, ev.clientY - areaBox.top, area.w, area.h)
      // The snap outline is drawn over the pages there: they freeze first,
      // and it shows once they are off screen.
      if (zone) claim?.reach(boxAt(slotPx(zone, area.w, area.h)), now)
      drawOutline(now)
      if (!raf) raf = requestAnimationFrame(paint)
    }
    const end = (place: boolean): void => {
      if (outline) outline.style.display = 'none'
      el.style.transform = ''
      el.removeAttribute('data-dragging')
      // The pages go back on screen only once the window is in its new
      // place (they are placed where the window is drawn).
      // The pages are let go even if placing throws, and the pictures
      // taken ahead that this drag never used (pages it never reached).
      try {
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
      } finally {
        claim?.release()
        warmPages(el, BROWSER_PREFETCH_DROP)
      }
    }
    track(e.currentTarget, e.pointerId, onMove, (place) => {
      if (raf) cancelAnimationFrame(raf)
      raf = 0
      if (!moving) return
      // Let go while held: a page is still on screen where the window would
      // land (or its own, at the old place). Wait for it (at most
      // `PAGE_HOLD_MS` from its freeze) before landing, or that page shows
      // for a frame where the window was. Gone or hidden meanwhile: end now.
      const target = zone ? boxAt(slotPx(zone, area.w, area.h)) : boxAt(next)
      // Let go before a frame drew the last move (a fast flick): the pages
      // where it lands freeze now, as a frame would have frozen them.
      if (place && !fixedRef.current) claim?.reach(target, performance.now())
      if (!place || fixedRef.current || !claim?.blocked(el, target, performance.now())) {
        end(place)
        return
      }
      landingRef.current = true
      let wait = 0
      let cap: ReturnType<typeof setTimeout> | null = null
      const land = (placed: boolean): void => {
        cancelAnimationFrame(wait)
        if (cap !== null) clearTimeout(cap)
        endRef.current = null
        landingRef.current = false
        end(placed)
      }
      wait = requestAnimationFrame(function settle() {
        if (claim?.blocked(el, target, performance.now())) wait = requestAnimationFrame(settle)
        else land(!fixedRef.current)
      })
      // No frames (a hidden app window): it lands at the hold's end anyway.
      cap = setTimeout(() => land(!fixedRef.current), PAGE_HOLD_MS)
      // Gone, hidden, filled or narrow meanwhile: no place, as mid-gesture.
      endRef.current = () => land(false)
    })
  }

  const startResize = (edge: ResizeEdge) => (e: React.PointerEvent<HTMLDivElement>): void => {
    if (props.fixed || landingRef.current || e.button !== 0) return
    const outline = props.outline.current
    if (!outline) return
    e.preventDefault()
    e.stopPropagation()
    props.onFocus()
    const start = { ...px }
    const sx = e.clientX
    const sy = e.clientY
    let next = start
    const parent = frameRef.current?.parentElement
    const work: OverlayRect = parent ? boxOf(parent) : { x: 0, y: 0, width: area.w, height: area.h }
    const scale = boxScale()
    const boxAt = (p: Px): OverlayRect => ({ x: work.x + p.x * scale, y: work.y + p.y * scale, width: p.w * scale, height: p.h * scale })
    // The outline is drawn over the pages it reaches, so they freeze, from
    // the first move (a press alone freezes nothing), and it shows once
    // the pages under it are off screen (over a page still there it would
    // not show).
    const claim = reachClaim(work, scale)
    let reached = false
    let raf = 0
    const draw = (): void => {
      raf = 0
      if (claim.blocked(null, boxAt(next), performance.now())) {
        raf = requestAnimationFrame(draw)
        return
      }
      Object.assign(outline.style, { display: 'block', left: `${next.x}px`, top: `${next.y}px`, width: `${next.w}px`, height: `${next.h}px` })
    }
    const onMove = (ev: PointerEvent): void => {
      next = resizedPx(start, edge, ev.clientX - sx, ev.clientY - sy, area.w, area.h)
      if (!reached) {
        reached = true
        claim.reach(boxAt(start), performance.now())
      }
      claim.reach(boxAt(next), performance.now())
      if (!raf) draw()
    }
    track(e.currentTarget, e.pointerId, onMove, (place) => {
      if (raf) cancelAnimationFrame(raf)
      raf = 0
      outline.style.display = 'none'
      // The new size first, then the pages back (placed at it), even if
      // placing throws.
      try {
        if (place && !fixedRef.current && (next.x !== start.x || next.y !== start.y || next.w !== start.w || next.h !== start.h)) props.onPlace(next, 'resize')
      } finally {
        claim.release()
      }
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
        // A drag may follow: have the desktop's pages' pictures ready for
        // it. Leaving without one lets them go (the pages may change).
        onPointerEnter={() => warmPages(frameRef.current, BROWSER_PREFETCH)}
        onPointerLeave={() => {
          if (!endRef.current) warmPages(frameRef.current, BROWSER_PREFETCH_DROP)
        }}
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
