// The hidden sidebar (edge-peek.ts has the rules, peek-hooks.ts
// what the pictures rail shares). With the sidebar collapsed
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
//     The line runs to the window's bottom (in Desktop mode from its top
//     too), over the bottom bar's edge; it takes no pointer, so the bar and
//     the zone's band are as they are.
//   - The panel: today's open sidebar (the children, tiles or list), sliding
//     in over the page with no layout change behind it (EdgePeekBox.tsx).
//   - The handle, "Show sidebar": a small button at the edge that opens it,
//     always there for the keyboard and screen readers, before the page in
//     the tab order. Hidden at rest where something can hover (drawn while
//     it has keyboard focus), drawn on touch (edge-peek.css). Pressed, the
//     sidebar slides in with focus on its » (which pins it open), and Esc
//     gives focus back to the handle. Where no input can hover, the bars
//     show their own » too (ShowSidebarButton.tsx): a few px of edge can't
//     be tapped.
//
// Positions are CSS px: the pointer's and the boxes' are turned into them
// (lib/app-zoom.ts), so the app zoom never moves the zone off its place.

import { useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { EDGE_PEEK_Z, EDGE_ZONE_WIDTH_PX, EdgePeekController, edgeZoneLeft, type EdgePlace } from './edge-peek'
import { needsYouTip, useNeedsYouNames } from './edge-peek-needs-you'
import { PeekBox } from './EdgePeekBox'
import { cssBox, edgeSample, onZoomChange, usePeekPick, usePeekClosers, usePeekHolds, usePeekPointer, useWidthInRow } from './peek-hooks'
import { setPageStrip } from '@/lib/page-layers'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { announceDesktopWindowMoved } from '@/lib/desktop-mode/window-moved'
import { useDesktopOnScreen } from '@/lib/desktop-mode/on-screen'
import { pageHeld } from '@/lib/page-held'
import { useDesktopOverviewStore } from '@/components/DesktopMode/DesktopOverview'
import { isSidebarResizing } from '@/stores/sidebar'
import { useReducedMotion } from '@/hooks/useReducedMotion'
import { useTip } from '@/lib/tip'
import { SHOW_SIDEBAR_LABEL } from './show-sidebar-label'
import { usePeekButtons } from './peek-buttons'
import './edge-peek.css'
import { useJoinedAgents } from './joined-agents'
import { JoinedContext } from './pictures-rail-context'

/** After the slide out (the slowest Style's medium motion is 220ms). */
const UNMOUNT_FALLBACK_MS = 400
/** A pointer this near the window's left edge (CSS px) is measured against
 *  the zone; further in, it can't be in it and nothing is read. */
const NEAR_EDGE_PX = 48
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

/** How the shell moves it (Layout.tsx): closing and opening slide.
 *  - `fromOpen`: the sidebar was just closed: it is drawn open first, then
 *    slides out past the edge, as an open peek closing does.
 *  - `pin`: it is opening to stay: it slides in (or, open already, stays),
 *    then `onPinned`, and the shell puts the open sidebar in its place.
 *    Set back before then, it turns round from where it is. */
export interface PeekMotion {
  fromOpen?: boolean
  pin?: boolean
  onPinned?: () => void
  /** Desktop mode's row (Layout): the line takes the window's whole height. */
  desktop?: boolean
}

export function EdgePeek({ width, view = 'home', children, fromOpen = false, pin = false, onPinned, desktop = false }: { width: number; view?: 'server' | 'home'; children: ReactNode } & PeekMotion): React.JSX.Element {
  const onScreen = useDesktopOnScreen()
  const overview = useDesktopOverviewStore((s) => s.open)
  const front = onScreen && !overview
  // Not in front (Settings, another page, Overview): nothing to slide.
  useEffect(() => {
    if (pin && !front) onPinned?.()
  }, [pin, front, onPinned])
  return (
    <div data-edge-peek="" style={{ zIndex: EDGE_PEEK_Z }}>
      {front ? (
        <EdgePeekLive width={width} view={view} fromOpen={fromOpen} pin={pin} onPinned={onPinned} desktop={desktop}>
          {children}
        </EdgePeekLive>
      ) : null}
    </div>
  )
}

function EdgePeekLive({ width: savedWidth, view, children, fromOpen = false, pin = false, onPinned, desktop = false }: { width: number; view: 'server' | 'home'; children: ReactNode } & PeekMotion): React.JSX.Element {
  const tip = useTip()
  const names = useNeedsYouNames()
  const reduced = useReducedMotion()
  const stripId = `edge-peek:${useId()}`
  const zoneRef = useRef<HTMLDivElement>(null)
  const boxRef = useRef<HTMLDivElement>(null)
  const panelRef = useRef<HTMLDivElement>(null)
  // Opened from the handle: focus goes into the sidebar once it is drawn.
  const focusIn = useRef(false)
  // Just closed: drawn open (in place of the pinned sidebar) for a frame,
  // then it slides out. Under reduced motion it is closed at once.
  const [arrive] = useState(() => fromOpen && !pin && !reduced)
  const [open, setOpen] = useState(false)
  const [mounted, setMounted] = useState(arrive)
  const [shown, setShown] = useState(arrive)
  // Who the line speaks for and the sidebar shows nowhere else, held while it
  // is drawn (joined-agents.ts); the kept-open sidebar has the same block.
  const joined = useJoinedAgents({ on: view === 'server', busy: mounted, still: true })
  // Shown and at rest (the slide in has ended): opening to stay may end.
  const [still, setStill] = useState(false)
  // Closed under a resting pointer: the zone and the panel don't open it
  // again until the pointer has left them and come back.
  const resting = useRef(fromOpen)
  // The zone's left edge: 0 where the window's edge is its screen's.
  const [left, setLeft] = useState(() => edgeZoneLeft(readPlace()))
  // The content row's top and height (CSS px): the zone and handle stay in it.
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

  const width = useWidthInRow(zoneRef, savedWidth)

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
      const b = cssBox(area, true)
      setBand((cur) => {
        const next = b && b.bottom - b.top > 0 ? { top: b.top, height: b.bottom - b.top } : null
        return cur && next && cur.top === next.top && cur.height === next.height ? cur : next
      })
    }
    measure()
    const ro = typeof ResizeObserver === 'function' ? new ResizeObserver(measure) : null
    ro?.observe(area)
    window.addEventListener('resize', measure)
    const offZoom = onZoomChange(measure)
    return () => {
      ro?.disconnect()
      window.removeEventListener('resize', measure)
      offZoom()
    }
    // Measured again on a switch of Desktop mode: the area moves with it,
    // also where its height stays the same.
  }, [desktop])

  // Near the edge, where the window is is read again (fullscreen, moved
  // against its screen's edge or away from it).
  usePeekPointer(ctl, zoneRef, { near: NEAR_EDGE_PX, onNear: () => setLeft(edgeZoneLeft(readPlace())), counts: () => !resting.current })
  // The pointer seen away from the zone and the box: it may open it again.
  useEffect(() => {
    const away = (e: PointerEvent): void => {
      if (!resting.current) return
      const at = document.elementFromPoint?.(e.clientX, e.clientY)
      if (!at || !(zoneRef.current?.contains(at) || boxRef.current?.contains(at))) resting.current = false
    }
    window.addEventListener('pointermove', away, true)
    return () => window.removeEventListener('pointermove', away, true)
  }, [])

  // Opening to stay: in (from closed, or turned round half way out), then
  // pinned once it is at rest; open already, at once. Set back: out again.
  const pinned = useRef(onPinned)
  pinned.current = onPinned
  useEffect(() => {
    if (!pin) return
    resting.current = false
    if (!ctl.open) ctl.show()
  }, [pin, ctl])
  const fromOpenDone = useRef(!arrive)
  const wasPin = useRef(pin)
  useEffect(() => {
    if (wasPin.current && !pin) {
      // Turned round while opening to stay: it closes, as it does when just closed.
      resting.current = true
      ctl.close()
    }
    wasPin.current = pin
  }, [pin, ctl])
  useEffect(() => {
    if (pin && open && still) pinned.current?.()
  }, [pin, open, still])
  usePeekClosers(open, ctl, { boxRef, zoneRef, pressInPanel, holdEls, closedByEscape, mouse })
  usePeekHolds(open, ctl, boxRef, holdEls)
  usePeekPick(ctl, mouse)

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

  // Opened from the handle: focus on the » that pins it open (the Server
  // view's list and tiles, Home's header), else the first control in it.
  useLayoutEffect(() => {
    if (!mounted || !focusIn.current) return
    focusIn.current = false
    const box = boxRef.current
    const target =
      box?.querySelector<HTMLElement>('[data-nav-collapse]:not([aria-hidden="true"]):not([inert])') ??
      box?.querySelector<HTMLElement>('button:not([disabled]), [href], input:not([disabled]), [tabindex]:not([tabindex="-1"])')
    target?.focus({ preventScroll: true })
  }, [mounted])

  // Mount on open; slide in from a drawn closed place; out, then unmount
  // (at once under reduced motion: nothing slides, so nothing to wait for).
  // Just closed, the open place has been drawn once: now it slides out.
  useLayoutEffect(() => {
    if (open) setMounted(true)
  }, [open])
  useLayoutEffect(() => {
    if (!mounted) return
    if (open) {
      void panelRef.current?.offsetWidth // the closed place is drawn first
      setShown(true)
      // At rest after the slide in (no slide under reduced motion, or no
      // end heard: a little after it at most).
      if (reduced) {
        setStill(true)
        return
      }
      const t = setTimeout(() => setStill(true), UNMOUNT_FALLBACK_MS)
      return () => clearTimeout(t)
    }
    setStill(false)
    if (!fromOpenDone.current) {
      fromOpenDone.current = true
      const frame = requestAnimationFrame(() => {
        void panelRef.current?.offsetWidth
        setShown(false)
      })
      const t = setTimeout(() => setMounted(false), UNMOUNT_FALLBACK_MS)
      return () => {
        cancelAnimationFrame(frame)
        clearTimeout(t)
      }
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
  // Desktop mode on macOS: the window's buttons show above it while drawn,
  // and the pointer on them keeps it open (peek-buttons.ts).
  usePeekButtons(ctl, zoneRef, mounted)

  // The zone over Browser pages, while nothing is drawn; measured again
  // when it moves or resizes and when the app zoom changes.
  useLayoutEffect(() => {
    const zone = zoneRef.current
    if (mounted || !zone) {
      setPageStrip(stripId, null)
      return
    }
    // With the needs-you line drawn (3px from the window's very edge), the
    // strip reaches the edge too, so a Browser page there never covers it.
    const put = (): void => {
      const r = zone.getBoundingClientRect()
      setPageStrip(stripId, names ? { x: 0, y: r.top, width: r.right, height: r.height } : r)
    }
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
  }, [mounted, stripId, left, band, names])

  useBrowserOverlay({ active: mounted, ref: boxRef, kind: 'popover', watch: width })

  // Only a measured band narrows the zone and handle; unmeasured they keep
  // their CSS place (the window's full height), never a height of 0. The
  // line starts under the top bar and runs to the window's bottom; in
  // Desktop mode it is the window's whole height (its CSS place).
  const rowBox = band ? { top: band.top, height: band.height, bottom: 'auto' } : undefined
  const lineBox = band && !desktop ? { top: band.top } : undefined
  const handleTop = band ? { top: band.top + band.height / 2 } : undefined
  return (
    <>
      {/* On the page itself, not in the room's row: the line stands at the
          window's very edge, in Glass's window inset, which the row (it cuts
          off what spills out of it) would clip once its slot has a layer of
          its own. Gone with the peek (Settings, Zen, Overview, slid out). */}
      {names && !mounted && typeof document !== 'undefined'
        ? createPortal(<span aria-hidden="true" data-edge-peek-line="" style={{ ...lineBox, zIndex: EDGE_PEEK_Z }} />, document.body)
        : null}
      <div
        ref={zoneRef}
        data-edge-peek-zone=""
        className="no-drag"
        style={{ left, width: EDGE_ZONE_WIDTH_PX, ...rowBox }}
        title={tip(needsYouTip(names))}
        onPointerDown={(e) => {
          if (e.button === 0 && (ctl.open || !pageHeld())) ctl.show()
        }}
        onDragEnter={(e) => ctl.zoneEnter(edgeSample(e), { drag: true })}
        onDragLeave={() => ctl.zoneLeave()}
        onDrop={() => ctl.zoneLeave()}
      />
      {/* Kept while open (hidden, out of the tab order), so Esc can give
          focus back to it. */}
      <button
        type="button"
        data-edge-peek-handle=""
        data-open={mounted ? '' : undefined}
        data-k2-chamfer="control"
        className="k2-focus no-drag"
        style={handleTop}
        aria-label={SHOW_SIDEBAR_LABEL}
        aria-expanded={mounted}
        tabIndex={mounted ? -1 : 0}
        title={tip(SHOW_SIDEBAR_LABEL)}
        onClick={() => {
          if (mounted || !(ctl.open || !pageHeld())) return
          focusIn.current = true
          ctl.show()
        }}
      >
        <span aria-hidden="true" data-edge-peek-grip="" />
      </button>
      {mounted && (
        <PeekBox
          boxRef={boxRef}
          panelRef={panelRef}
          ctl={ctl}
          mouse={mouse}
          width={width}
          shown={shown}
          closing={!open}
          onSettled={(isShown) => {
            if (!isShown) return setMounted(false)
            setStill(true)
            announceDesktopWindowMoved()
          }}
        >
          <JoinedContext.Provider value={view === 'server' ? joined : null}>{children}</JoinedContext.Provider>
        </PeekBox>
      )}
    </>
  )
}
