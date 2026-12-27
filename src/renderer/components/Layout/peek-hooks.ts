// What the collapsed sidebar's two styles share: the hidden one, peeking
// from the edge (EdgePeek.tsx), and the pictures rail, sliding out
// (PicturesRail.tsx). Each hook wires one part of the DOM to the rules in
// edge-peek.ts: the pointer resting in the zone, what closes it, what holds
// it open. Positions are CSS px (lib/app-zoom.ts).

import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react'
import { HOLD_CLAIM, HOLD_FOCUS, type EdgePeekController, type EdgeSample } from './edge-peek'
import { overlayClaims, subscribeOverlayClaims, type OverlayKind } from '@/lib/browser-overlay'
import { elementAt, pageHeld } from '@/lib/page-held'
import { boxScale, clientToCssPx } from '@/lib/app-zoom'
import { useHomePick } from '@/lib/home-pick'

/** Claims that appear while it is open and keep it open: a menu, popover or
 *  dialog it opened, a drag out of it. */
export const HOLD_KINDS: ReadonlySet<OverlayKind> = new Set(['menu', 'popover', 'modal', 'drag'])
/** A Desktop window being moved by its title bar (DesktopWindowFrame). */
const WINDOW_DRAGGING = '[data-desktop-window][data-dragging]'

/** A click on one of these in the sidebar switches agent: a pick. */
const AGENT_PICK = '[data-project-id], [data-agent-row], [data-active-row]'
/** Home's rows and tiles say so themselves when they open (lib/home-pick):
 *  one that can't open keeps it. */
const HOME_PICK = '[data-home-row], [data-home-tile]'

/** A click there picks an agent, by where it is. */
export function isAgentPick(target: EventTarget | null): boolean {
  return target instanceof Element && !target.closest(HOME_PICK) && !!target.closest(AGENT_PICK)
}

/** A measured box (window px, or CSS px on WebKit 17 and 18) in CSS px; null
 *  when not drawn (no height; no width either, unless `noWidth`: the edge
 *  peek's slot has none by design). */
export function cssBox(el: Element | null, noWidth = false): { left: number; right: number; top: number; bottom: number } | null {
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

export function edgeSample(e: { clientX: number; clientY: number; timeStamp: number }): EdgeSample {
  return { x: clientToCssPx(e.clientX), y: clientToCssPx(e.clientY), t: e.timeStamp }
}

/** Calls `fn` when the app zoom changes (it is <html>'s style). */
export function onZoomChange(fn: () => void): () => void {
  if (typeof MutationObserver === 'undefined') return () => {}
  const mo = new MutationObserver(fn)
  mo.observe(document.documentElement, { attributes: true, attributeFilter: ['style'] })
  return () => mo.disconnect()
}

/** The pointer against the zone, by position, from the window: a pointer
 *  held by an element still reaches here. With a button held (a window or a
 *  split dragged, text selected) it never opens; a drag and drop comes as
 *  the zone's own drag events. `near`: further in than this it can't be in
 *  the zone and nothing is read; nearer, `onNear` runs first (where the
 *  window is can have changed), as it does on resize, fullscreen and focus.
 *  `counts`: more to ask before the pointer counts as in the zone. */
export function usePeekPointer(
  ctl: EdgePeekController,
  zoneRef: RefObject<Element | null>,
  opts: { near: number; onNear?: () => void; counts?: (e: PointerEvent) => boolean },
): void {
  const o = useRef(opts)
  o.current = opts
  useEffect(() => {
    let outside = true
    let wasIn = false
    const place = (): void => o.current.onNear?.()
    const onMove = (e: PointerEvent): void => {
      if (e.pointerType === 'touch') return
      const s = edgeSample(e)
      let now = false
      // The page held (a modal dialog, something over it, the pointer in a
      // popover or menu; not one of its own: it is open then) keeps it shut.
      if (s.x < o.current.near && e.buttons === 0 && !document.querySelector(WINDOW_DRAGGING) && (ctl.open || !pageHeld(null, elementAt(e.clientX, e.clientY)))) {
        place()
        const r = cssBox(zoneRef.current)
        now = !!r && s.x >= r.left && s.x < r.right && s.y >= r.top && s.y < r.bottom && (o.current.counts?.(e) ?? true)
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
  }, [ctl, zoneRef])
}

/** Open: Esc, a click into the page, leaving the window for a page or app. */
export function usePeekClosers(
  open: boolean,
  ctl: EdgePeekController,
  refs: {
    boxRef: RefObject<Element | null>
    zoneRef: RefObject<Element | null>
    /** A press that started in the panel is under way (a drag of it). */
    pressInPanel: RefObject<boolean>
    /** Elements of the claims that hold it open. */
    holdEls: RefObject<Element[]>
    closedByEscape: RefObject<boolean>
    /** Set at each press: a mouse's (or a trackpad's), not a finger's or a pen's. */
    mouse: RefObject<boolean>
  },
): void {
  const { boxRef, zoneRef, pressInPanel, holdEls, closedByEscape, mouse } = refs
  useEffect(() => {
    if (!open) return
    const inside = (t: EventTarget | null): boolean =>
      t instanceof Node &&
      (!!boxRef.current?.contains(t) ||
        !!zoneRef.current?.contains(t) ||
        // Its resize edge, wherever it is drawn (GapEdge).
        (t instanceof Element && !!t.closest('[data-resize-edge]')) ||
        // Desktop mode's corner above it (the window's buttons' strip): a
        // press, a drag of the window or a double-click there is its own.
        (t instanceof Element && !!t.closest('[data-desktop-sidebar-top]')) ||
        holdEls.current.some((el) => el.contains(t)))
    const onDown = (e: PointerEvent): void => {
      mouse.current = e.pointerType !== 'touch' && e.pointerType !== 'pen'
      pressInPanel.current = !!boxRef.current?.contains(e.target as Node)
      if (!inside(e.target)) ctl.close()
    }
    const onUp = (): void => {
      pressInPanel.current = false
    }
    // Esc in a text field of it (a rename) is the field's; the search field
    // never holds text (typing opens the palette), so there it closes too.
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === 'Escape' && !e.defaultPrevented && !(isEditable(document.activeElement) && !document.activeElement!.matches('[data-home-palette-input]')) && ctl.dismiss()) {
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
  }, [open, ctl, boxRef, zoneRef, pressInPanel, holdEls, closedByEscape, mouse])
}

/** A menu, popover, dialog or drag that comes while it is open holds it. */
export function usePeekHolds(open: boolean, ctl: EdgePeekController, boxRef: RefObject<Element | null>, holdEls: RefObject<Element[]>): void {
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
  }, [open, ctl, boxRef, holdEls])
}

/** A drag and drop over it (a file, an agent) counts as the pointer over it. */
export function usePeekDrag(ctl: EdgePeekController): { onDragEnter: () => void; onDragLeave: () => void } {
  const drags = useRef(0)
  useEffect(() => {
    const end = (): void => {
      if (drags.current === 0) return
      drags.current = 0
      ctl.panelLeave()
    }
    window.addEventListener('drop', end, true)
    window.addEventListener('dragend', end, true)
    return () => {
      window.removeEventListener('drop', end, true)
      window.removeEventListener('dragend', end, true)
    }
  }, [ctl])
  return {
    onDragEnter: () => {
      if (drags.current++ === 0) ctl.panelEnter()
    },
    onDragLeave: () => {
      if (drags.current > 0 && --drags.current === 0) ctl.panelLeave()
    },
  }
}

/** A pick: switching agent (a click, a key), and in Home any row or tile that
 *  opens (another server's agent, a person or channel, a Grok Bot, the one
 *  already open), ⌘1–9 and ⌘K (lib/home-pick). It stays while the pointer is
 *  over it, else it closes (edge-peek.ts, `picked`). `mouse`: the last press
 *  was a mouse's (usePeekClosers). */
export function usePeekPick(ctl: EdgePeekController, mouse: RefObject<boolean>): void {
  useHomePick(() => ctl.picked(mouse.current))
}

/** The sidebar's width over the page: the saved one, or the content row's in
 *  a window narrower than that, so its right edge and its resize edge stay
 *  on screen. `inSlot`: an element drawn directly in the row's slot.
 *  Unmeasured, the saved width. */
export function useWidthInRow(inSlot: RefObject<Element | null>, saved: number): number {
  const [rowWidth, setRowWidth] = useState<number | null>(null)
  useLayoutEffect(() => {
    const row = inSlot.current?.parentElement?.parentElement
    if (!row) return
    const measure = (): void => {
      const r = cssBox(row)
      setRowWidth(r ? Math.floor(r.right - r.left) : null)
    }
    measure()
    const ro = typeof ResizeObserver === 'function' ? new ResizeObserver(measure) : null
    ro?.observe(row)
    window.addEventListener('resize', measure)
    const offZoom = onZoomChange(measure)
    return () => {
      ro?.disconnect()
      window.removeEventListener('resize', measure)
      offZoom()
    }
  }, [inSlot])
  return rowWidth !== null && rowWidth < saved ? rowWidth : saved
}
