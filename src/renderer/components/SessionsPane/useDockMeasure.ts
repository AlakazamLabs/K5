// Where the Sessions pane may float, measured from the Chat tab's shown body:
//   - the bottom of the header's button row (its right group): the pane sits
//     12px under it;
//   - the top of the message box (the pane's place no longer reads it:
//     useSessionsPanePlace);
//   - the free margin right of the Thread's message column, which never
//     moves for the pane.
// Re-measured when the column resizes and when the body's contents change
// (a view switch, the header or message box mounting).
//
// Everything here is CSS px, what the pane's top, width and max-height mean.
// Under the app zoom (CSS zoom on <html>) getBoundingClientRect answers in
// window px, so each measured length is divided by the page's measured
// scale (as the Thread's own dock does): the zoom where the engine reports
// window px, 1 where it already reports CSS px.

import { useLayoutEffect, useState, type RefObject } from 'react'
import { cssViewport, measuredScale } from '@/lib/app-zoom'
import { PANE_GAP } from '@/lib/sessions-dock-layout'

export interface DockMeasure {
  /** px from the dock's top to the header's button row bottom. */
  headerBottom: number
  /** px from the dock's top to the message box top (null: no message box). */
  boxTop: number | null
  /** px between the message column's right edge and the dock's right edge
   *  (0 when there is no Thread column: Terminal and Chatter views). */
  margin: number
  width: number
  height: number
}

/** A tab id as a quoted attribute value. */
function bodySelector(tabId: string): string {
  return `[data-tab-id="${tabId.replace(/["\\]/g, '\\$&')}"]`
}

/** The shown body: a kept chat is on the stage beside its tab's body and says the same id (pinnedChatPlace.ts). One
 *  out of sight says it too, 20,000 px away: never that one. */
function shownBody(root: HTMLElement, tabId: string | null): HTMLElement | null {
  if (!tabId) return null
  const body = bodySelector(tabId)
  return root.querySelector<HTMLElement>(`[data-retained-chat]:not([data-pinned-chat-parked])${body}`) ?? root.querySelector<HTMLElement>(body)
}

const SAME = (a: DockMeasure | null, b: DockMeasure): boolean =>
  !!a && a.headerBottom === b.headerBottom && a.boxTop === b.boxTop && a.margin === b.margin && a.width === b.width && a.height === b.height

/** The measure, read from the DOM under `host` for the shown body `bodyTabId`. */
export function measureDock(host: HTMLElement, bodyTabId: string | null): DockMeasure {
  const scale = measuredScale()
  const css = (windowPx: number): number => Math.round(windowPx / scale)
  const h = host.getBoundingClientRect()
  // The dock is a layer beside the tab bodies, over the same column: look
  // for the shown body in the column that holds both.
  const root = host.parentElement ?? host
  const body = shownBody(root, bodyTabId)
  const header = body?.querySelector<HTMLElement>('[data-session-header]') ?? null
  const right = header?.lastElementChild instanceof HTMLElement ? header.lastElementChild : header
  // The button row's bottom: the group's buttons (the group itself can be as
  // tall as the name's object beside it, or hold a note under the buttons).
  const kids = right ? Array.from(right.querySelectorAll('button')).map((c) => c.getBoundingClientRect()).filter((r) => r.height > 0) : []
  const rr = kids.length > 0 ? { bottom: Math.max(...kids.map((r) => r.bottom)), height: 1 } : right?.getBoundingClientRect()
  const box = body?.querySelector<HTMLElement>('[data-testid="agent-session-thread-compose-box"]') ?? null
  const br = box?.getBoundingClientRect()
  // The message box carries the column's cap, centred: its right edge is the
  // column's. Hidden (display:none) boxes measure 0 wide.
  const margin = br && br.width > 0 ? Math.max(0, css(h.right - br.right)) : 0
  return {
    headerBottom: rr && rr.height > 0 ? css(rr.bottom - h.top) : 44,
    boxTop: br && br.height > 0 ? css(br.top - h.top) : null,
    margin,
    width: css(h.width),
    height: css(h.height),
  }
}

/** The Sessions button's right and bottom edges in CSS px (the tray is a
 *  fixed box placed from them), or the window's top right. */
export function anchorEdgesOf(button: HTMLElement | null): { right: number; bottom: number } {
  if (!button) return { right: cssViewport().width - PANE_GAP, bottom: 48 }
  const scale = measuredScale()
  const r = button.getBoundingClientRect()
  return { right: r.right / scale, bottom: r.bottom / scale }
}

/** The last place each dock's tray hung from a button on screen. */
const lastEdges = new Map<string, { right: number; bottom: number }>()

/** Where dock `key`'s tray hangs from: the button on screen (`dockAnchor`), else the last one it hung from (no
 *  button on screen for a moment, mid-swap), else the window's top right. Never from a button out of the window,
 *  nor past its right edge. */
export function trayAnchorEdges(key: string, button: HTMLElement | null): { right: number; bottom: number } {
  if (button) {
    const edges = anchorEdgesOf(button)
    lastEdges.set(key, edges)
    return edges
  }
  const last = lastEdges.get(key)
  // The window may have got narrower since: still under the window's right edge.
  return last ? { right: Math.min(last.right, cssViewport().width - PANE_GAP), bottom: last.bottom } : anchorEdgesOf(null)
}

export function useDockMeasure(host: RefObject<HTMLElement | null>, bodyTabId: string | null, enabled: boolean): DockMeasure | null {
  const [m, setM] = useState<DockMeasure | null>(null)
  // The chat can come into its place after the tab has (a first visit): measure that one then.
  const [bodies, setBodies] = useState(0)
  useLayoutEffect(() => {
    const el = host.current
    if (!enabled || !el) {
      setM(null)
      return
    }
    let raf = 0
    const run = (): void => {
      raf = 0
      const next = measureDock(el, bodyTabId)
      setM((prev) => (SAME(prev, next) ? prev : next))
    }
    const soon = (): void => {
      if (!raf) raf = requestAnimationFrame(run)
    }
    run()
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(soon)
    ro?.observe(el)
    const body = shownBody(el.parentElement ?? el, bodyTabId)
    if (body) ro?.observe(body)
    const mo = typeof MutationObserver === 'undefined' ? null : new MutationObserver(soon)
    mo?.observe(body ?? el, { childList: true, subtree: true, attributes: true, attributeFilter: ['style', 'class'] })
    const stage = (el.parentElement ?? el).querySelector('[data-pinned-chat-stage]')
    const moved = (): void => {
      if (shownBody(el.parentElement ?? el, bodyTabId) !== body) setBodies((n) => n + 1)
    }
    // Chats that come and go, and which is shown; nothing that happens inside one (every word of an answer).
    const watches = stage && typeof MutationObserver !== 'undefined' ? [new MutationObserver(moved), new MutationObserver(moved)] : []
    if (stage) {
      watches[0]?.observe(stage, { childList: true })
      watches[1]?.observe(stage, { subtree: true, attributes: true, attributeFilter: ['data-pinned-chat-parked', 'data-tab-id'] })
    }
    window.addEventListener('resize', soon)
    return () => {
      for (const w of watches) w.disconnect()
      if (raf) cancelAnimationFrame(raf)
      ro?.disconnect()
      mo?.disconnect()
      window.removeEventListener('resize', soon)
    }
  }, [host, bodyTabId, enabled, bodies])
  return m
}
