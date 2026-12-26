// The hidden sidebar (edge-peek.ts has the rules). With the sidebar collapsed
// (in every view), Layout puts this first in its row where the open sidebar
// was: it takes no width, so the page starts at the window's left.
//
//   - Only while Home or the Server view is really in front (not under
//     Settings, Zen, another page or Desktop mode's Overview): otherwise
//     the slot is empty, so no timer, strip, line or listener is left
//     behind.
//   - The edge zone: a thin strip at the window's left edge (in a couple of
//     px from it unless the window's edge is its screen's), as tall as the
//     content row: never over the top or bottom bar. A Browser page lying
//     under it is a native view that would take the pointer, so while
//     nothing is open the zone is in every page's `minus` (`setPageStrip`).
//   - At rest it draws nothing, or a thin steady line in the needs-you
//     colour while somebody needs you, its tip naming who. No unread mark.
//   - The panel: today's open sidebar (the children, tiles or list), sliding
//     in over the page with no layout change behind it (EdgePeekBox.tsx).
//   - Touch has no hover: a small handle at the edge opens it. The bars'
//     "Show sidebar" button (ShowSidebarButton.tsx) is the way back for all.
//
// Positions are CSS px: the pointer's and the boxes' are turned into them
// (lib/app-zoom.ts), so the app zoom never moves the zone off its place.

import { useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { EDGE_PEEK_Z, EDGE_ZONE_WIDTH_PX, EdgePeekController, HOLD_CLAIM, HOLD_FOCUS, edgeZoneLeft, type EdgePlace, type EdgeSample } from './edge-peek'
import { needsYouTip, useNeedsYouNames } from './edge-peek-needs-you'
import { PeekBox } from './EdgePeekBox'
import { setPageStrip } from '@/lib/page-layers'
import { overlayClaims, subscribeOverlayClaims, useBrowserOverlay, type OverlayKind } from '@/lib/browser-overlay'
import { announceDesktopWindowMoved } from '@/lib/desktop-mode/window-moved'
import { useDesktopOnScreen } from '@/lib/desktop-mode/on-screen'
import { isModalOpen } from '@/lib/workspace-switch-focus'
import { useDesktopOverviewStore } from '@/components/DesktopMode/DesktopOverview'
import { boxScale, clientToCssPx } from '@/lib/app-zoom'
import { isSidebarResizing } from '@/stores/sidebar'
import { useHomePick } from '@/lib/home-pick'
import { useReducedMotion } from '@/hooks/useReducedMotion'
import { useTip } from '@/lib/tip'
import './edge-peek.css'

/** Claims that appear while it is open and keep it open: a menu, popover or
 *  dialog it opened, a drag out of it. */
const HOLD_KINDS: ReadonlySet<OverlayKind> = new Set(['menu', 'popover', 'modal', 'drag'])
/** After the slide out (the slowest Style's medium motion is 220ms). */
const UNMOUNT_FALLBACK_MS = 400
/** A pointer this near the window's left edge (CSS px) is measured against
 *  the zone; further in, it can't be in it and nothing is read. */
const NEAR_EDGE_PX = 48
/** A Desktop window being moved by its title bar (DesktopWindowFrame). */
const WINDOW_DRAGGING = '[data-desktop-window][data-dragging]'

function isWindowFullscreen(): boolean {
  if (typeof document !== 'undefined' && document.fullscreenElement) return true
  const s = typeof window !== 'undefined' ? window.screen : undefined
  return !!s && s.width > 0 && window.outerWidth >= s.width && window.outerHeight >= s.height
}

/** Where this window is, for the zone's left edge (edge-peek.ts). A window
 *  can move without a resize, so this is read again near the edge. */
function readPlace(): EdgePlace {
  const s = window.screen as (Screen & { availLeft?: number }) | undefined
  return {
    fullscreen: isWindowFullscreen(),
    windowLeft: typeof window.screenX === 'number' ? window.screenX : 0,
    screenLeft: typeof s?.availLeft === 'number' ? s.availLeft : 0,
  }
}

/** A measured box (window px, or CSS px on WebKit 17 and 18) in CSS px; null
 *  when not drawn (no height; no width either, unless `noWidth`: the slot
 *  has none by design). */
function cssBox(el: Element | null, noWidth = false): { left: number; right: number; top: number; bottom: number } | null {
  if (!el) return null
  const r = el.getBoundingClientRect()
  if (!(r.height > 0) || (!noWidth && !(r.width > 0))) return null
  const s = boxScale()
  return { left: r.left / s, right: r.right / s, top: r.top / s, bottom: r.bottom / s }
}

function isEditable(el: Element | null): boolean {
  if (!(el instanceof HTMLElement)) return false
  return el.isContentEditable || el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement
}

function sample(e: { clientX: number; clientY: number; timeStamp: number }): EdgeSample {
  return { x: clientToCssPx(e.clientX), y: clientToCssPx(e.clientY), t: e.timeStamp }
}

/** Calls `fn` when the app zoom changes (it is <html>'s style). */
function onZoomChange(fn: () => void): () => void {
  if (typeof MutationObserver === 'undefined') return () => {}
  const mo = new MutationObserver(fn)
  mo.observe(document.documentElement, { attributes: true, attributeFilter: ['style'] })
  return () => mo.disconnect()
}

export function EdgePeek({ width, children }: { width: number; children: ReactNode }): React.JSX.Element {
  const onScreen = useDesktopOnScreen()
  const overview = useDesktopOverviewStore((s) => s.open)
  const front = onScreen && !overview
  return (
    <div data-edge-peek="" style={{ zIndex: EDGE_PEEK_Z }}>
      {front ? <EdgePeekLive width={width}>{children}</EdgePeekLive> : null}
    </div>
  )
}

function EdgePeekLive({ width: savedWidth, children }: { width: number; children: ReactNode }): React.JSX.Element {
  const tip = useTip()
  const names = useNeedsYouNames()
  const reduced = useReducedMotion()
  const stripId = `edge-peek:${useId()}`
  const zoneRef = useRef<HTMLDivElement>(null)
  const boxRef = useRef<HTMLDivElement>(null)
  const panelRef = useRef<HTMLDivElement>(null)
  const [open, setOpen] = useState(false)
  const [mounted, setMounted] = useState(false)
  const [shown, setShown] = useState(false)
  // The zone's left edge: 0 where the window's edge is its screen's.
  const [left, setLeft] = useState(() => edgeZoneLeft(readPlace()))
  // The content row's top and height (CSS px): the zone and line stay in it.
  const [band, setBand] = useState<{ top: number; height: number } | null>(null)
  // A press that started in the panel is under way (a drag of it).
  const pressInPanel = useRef(false)
  // The last press was a mouse's (or a trackpad's).
  const mouse = useRef(true)
  // Elements of the claims that hold it open (a click in them isn't the page).
  const holdEls = useRef<Element[]>([])
  // Where focus was when it opened, to give back when Esc closes it.
  const savedFocus = useRef<HTMLElement | null>(null)
  const closedByEscape = useRef(false)
  const [ctl] = useState(
    () => new EdgePeekController(setOpen, { busy: () => pressInPanel.current || isSidebarResizing() }),
  )
  useEffect(() => () => ctl.dispose(), [ctl])

  // The content row's width (CSS px): in a window narrower than the saved
  // width the panel is the row's width, so its right edge and its resize
  // edge stay on screen. Unmeasured, the saved width.
  const [rowWidth, setRowWidth] = useState<number | null>(null)
  const width = rowWidth !== null && rowWidth < savedWidth ? rowWidth : savedWidth

  // The content row's band, followed on resize and zoom: the room's own area
  // beside it (in Desktop mode under the window buttons' strip), else the slot.
  // The slot is read through the zone (its child, drawn on every render): a
  // ref of EdgePeek's own isn't attached yet when this first runs.
  useLayoutEffect(() => {
    const slot = zoneRef.current?.parentElement
    if (!slot) return
    const row = slot.parentElement
    const area = (row && Array.from(row.children).find((el) => el.hasAttribute('data-call-tile-area'))) ?? slot
    const measure = (): void => {
      const r = row ? cssBox(row) : null
      setRowWidth(r ? Math.floor(r.right - r.left) : null)
      const b = cssBox(area, true)
      setBand((cur) => {
        const next = b && b.bottom - b.top > 0 ? { top: b.top, height: b.bottom - b.top } : null
        return cur && next && cur.top === next.top && cur.height === next.height ? cur : next
      })
    }
    measure()
    const ro = typeof ResizeObserver === 'function' ? new ResizeObserver(measure) : null
    ro?.observe(area)
    if (row) ro?.observe(row)
    window.addEventListener('resize', measure)
    const offZoom = onZoomChange(measure)
    return () => {
      ro?.disconnect()
      window.removeEventListener('resize', measure)
      offZoom()
    }
  }, [])

  // The pointer against the zone, by position, from the window: a pointer
  // held by an element still reaches here. With a button held (a window or
  // a split dragged, text selected) it never opens; a drag and drop comes as
  // the zone's own drag events. Near the edge, where the window is is read
  // again (fullscreen, moved against its screen's edge or away from it), and
  // on resize, fullscreen and focus.
  useEffect(() => {
    let outside = true
    let wasIn = false
    const place = (): void => setLeft(edgeZoneLeft(readPlace()))
    const onMove = (e: PointerEvent): void => {
      if (e.pointerType === 'touch') return
      const s = sample(e)
      let now = false
      // A dialog open (not one of its own: it is open then) keeps it shut.
      if (s.x < NEAR_EDGE_PX && e.buttons === 0 && !document.querySelector(WINDOW_DRAGGING) && (ctl.open || !isModalOpen())) {
        place()
        const r = cssBox(zoneRef.current)
        now = !!r && s.x >= r.left && s.x < r.right && s.y >= r.top && s.y < r.bottom
      }
      if (now && !wasIn) ctl.zoneEnter(s, { outside })
      else if (now) ctl.zoneMove(s)
      else if (wasIn) ctl.zoneLeave()
      wasIn = now
      outside = false
    }
    const onOut = (e: MouseEvent): void => {
      if (e.relatedTarget !== null) return
      outside = true
      if (wasIn) ctl.zoneLeave()
      wasIn = false
    }
    window.addEventListener('pointermove', onMove, { capture: true, passive: true })
    document.addEventListener('mouseout', onOut)
    window.addEventListener('resize', place)
    window.addEventListener('focus', place)
    document.addEventListener('fullscreenchange', place)
    return () => {
      window.removeEventListener('pointermove', onMove, { capture: true })
      document.removeEventListener('mouseout', onOut)
      window.removeEventListener('resize', place)
      window.removeEventListener('focus', place)
      document.removeEventListener('fullscreenchange', place)
    }
  }, [ctl])

  // Open: Esc, a click into the page, leaving the window for a page or app.
  useEffect(() => {
    if (!open) return
    const inside = (t: EventTarget | null): boolean =>
      t instanceof Node &&
      (!!boxRef.current?.contains(t) ||
        !!zoneRef.current?.contains(t) ||
        // Its resize edge, wherever it is drawn (GapEdge).
        (t instanceof Element && !!t.closest('[data-resize-edge]')) ||
        holdEls.current.some((el) => el.contains(t)))
    const onDown = (e: PointerEvent): void => {
      mouse.current = e.pointerType !== 'touch' && e.pointerType !== 'pen'
      pressInPanel.current = !!boxRef.current?.contains(e.target as Node)
      if (!inside(e.target)) ctl.close()
    }
    const onUp = (): void => {
      pressInPanel.current = false
    }
    // Esc in a text field of it (a rename) is the field's.
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === 'Escape' && !e.defaultPrevented && !isEditable(document.activeElement) && ctl.dismiss()) {
        closedByEscape.current = true
      }
    }
    const onBlur = (): void => {
      ctl.windowBlurred()
    }
    window.addEventListener('pointerdown', onDown, true)
    window.addEventListener('pointerup', onUp, true)
    window.addEventListener('pointercancel', onUp, true)
    window.addEventListener('keydown', onKey)
    window.addEventListener('blur', onBlur)
    return () => {
      window.removeEventListener('pointerdown', onDown, true)
      window.removeEventListener('pointerup', onUp, true)
      window.removeEventListener('pointercancel', onUp, true)
      window.removeEventListener('keydown', onKey)
      window.removeEventListener('blur', onBlur)
      pressInPanel.current = false
    }
  }, [open, ctl])

  // A menu, popover, dialog or drag that comes while it is open holds it.
  useEffect(() => {
    if (!open) return
    const before = new Set(overlayClaims().map((c) => c.id))
    const check = (): void => {
      const box = boxRef.current
      const mine = overlayClaims().filter((c) => !before.has(c.id) && HOLD_KINDS.has(c.kind) && c.element !== box)
      holdEls.current = mine.map((c) => c.element).filter((el): el is Element => el !== null)
      ctl.hold(HOLD_CLAIM, mine.length > 0)
    }
    check()
    const off = subscribeOverlayClaims(check)
    return () => {
      off()
      holdEls.current = []
      ctl.hold(HOLD_CLAIM, false)
      ctl.hold(HOLD_FOCUS, false)
    }
  }, [open, ctl])

  // Focus: kept on open; given back when Esc closes it and focus was in the
  // panel (or nowhere). A click outside, an agent pick or leaving the window
  // never moves it.
  useLayoutEffect(() => {
    if (open) {
      const a = document.activeElement
      savedFocus.current = a instanceof HTMLElement && a !== document.body && !boxRef.current?.contains(a) ? a : null
      closedByEscape.current = false
      return
    }
    const saved = savedFocus.current
    const byEscape = closedByEscape.current
    savedFocus.current = null
    closedByEscape.current = false
    if (!byEscape || !saved || !saved.isConnected) return
    const a = document.activeElement
    if (!a || a === document.body || !!boxRef.current?.contains(a)) saved.focus({ preventScroll: true })
  }, [open])

  // A pick: switching agent (a click, a key), and in Home any row or tile
  // that opens (another server's agent, a person or channel, a Grok Bot, the
  // one already open), ⌘1–9 and ⌘K (lib/home-pick). It stays while the pointer
  // is over it, else it closes.
  useHomePick(() => ctl.picked(mouse.current))

  // Mount on open; slide in from a drawn closed place; out, then unmount
  // (at once under reduced motion: nothing slides, so nothing to wait for).
  useLayoutEffect(() => {
    if (open) setMounted(true)
  }, [open])
  useLayoutEffect(() => {
    if (!mounted) return
    if (open) {
      void panelRef.current?.offsetWidth // the closed place is drawn first
      setShown(true)
      return
    }
    setShown(false)
    if (reduced) {
      setMounted(false)
      return
    }
    const t = setTimeout(() => setMounted(false), UNMOUNT_FALLBACK_MS)
    return () => clearTimeout(t)
  }, [open, mounted, reduced])
  // Pages and resize edges beside it place themselves again.
  useEffect(() => {
    if (!mounted) announceDesktopWindowMoved()
  }, [mounted])

  // The zone over Browser pages, while nothing is drawn; measured again
  // when it moves or resizes and when the app zoom changes.
  useLayoutEffect(() => {
    const zone = zoneRef.current
    if (mounted || !zone) {
      setPageStrip(stripId, null)
      return
    }
    const put = (): void => setPageStrip(stripId, zone.getBoundingClientRect())
    put()
    const ro = typeof ResizeObserver === 'function' ? new ResizeObserver(put) : null
    ro?.observe(zone)
    window.addEventListener('resize', put)
    const offZoom = onZoomChange(put)
    return () => {
      ro?.disconnect()
      window.removeEventListener('resize', put)
      offZoom()
      setPageStrip(stripId, null)
    }
  }, [mounted, stripId, left, band])

  useBrowserOverlay({ active: mounted, ref: boxRef, kind: 'popover', watch: width })

  // Only a measured band narrows the zone, line and handle; unmeasured they
  // keep their CSS place (the window's full height), never a height of 0.
  const rowBox = band ? { top: band.top, height: band.height, bottom: 'auto' } : undefined
  const handleTop = band ? { top: band.top + band.height / 2 } : undefined
  return (
    <>
      {names && !mounted ? <span aria-hidden="true" data-edge-peek-line="" style={rowBox} /> : null}
      <div
        ref={zoneRef}
        data-edge-peek-zone=""
        className="no-drag"
        style={{ left, width: EDGE_ZONE_WIDTH_PX, ...rowBox }}
        title={tip(needsYouTip(names))}
        onPointerDown={(e) => {
          if (e.button === 0 && (ctl.open || !isModalOpen())) ctl.show()
        }}
        onDragEnter={(e) => ctl.zoneEnter(sample(e), { drag: true })}
        onDragLeave={() => ctl.zoneLeave()}
        onDrop={() => ctl.zoneLeave()}
      />
      {!mounted && (
        <button
          type="button"
          data-edge-peek-handle=""
          className="k2-focus no-drag"
          style={handleTop}
          aria-label="Open workspaces sidebar"
          title={tip('Open workspaces sidebar')}
          onClick={() => {
            if (ctl.open || !isModalOpen()) ctl.show()
          }}
        />
      )}
      {mounted && (
        <PeekBox
          boxRef={boxRef}
          panelRef={panelRef}
          ctl={ctl}
          mouse={mouse}
          width={width}
          shown={shown}
          closing={!open}
          onSettled={(isShown) => (isShown ? announceDesktopWindowMoved() : setMounted(false))}
        >
          {children}
        </PeekBox>
      )}
    </>
  )
}
