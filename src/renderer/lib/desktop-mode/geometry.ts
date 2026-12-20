// Desktop mode: where a window sits, pure. The shared layout stores
// fractions of the work area (the canvas; the bottom bar is outside it);
// these turn them into pixels on this screen and back, draw snapped windows
// from their slot, keep the smallest size, and pick a spot for a new window
// beside the focused one, never on top of it.

import { DESKTOP_LIMITS, DESKTOP_MIN_WINDOW_PX, type DesktopRect, type DesktopSlot, type DesktopWindow } from './types'

export interface Px {
  x: number
  y: number
  w: number
  h: number
}

/** The gap between snapped windows and the work area's edge, in px. */
export const DESKTOP_SNAP_GAP_PX = 8
/** How far a new window steps from the focused one, in px. */
export const DESKTOP_CASCADE_PX = 24

function clamp(v: number, lo: number, hi: number): number {
  return Math.min(hi, Math.max(lo, v))
}

/** A slot's pixels in an area of `w`×`h`. */
export function slotPx(slot: DesktopSlot, w: number, h: number, gap = DESKTOP_SNAP_GAP_PX): Px {
  const hw = Math.round((w - gap) / 2)
  const hh = Math.round((h - gap) / 2)
  switch (slot) {
    case 'l':
      return { x: 0, y: 0, w: hw, h }
    case 'r':
      return { x: hw + gap, y: 0, w: w - hw - gap, h }
    case 'tl':
      return { x: 0, y: 0, w: hw, h: hh }
    case 'tr':
      return { x: hw + gap, y: 0, w: w - hw - gap, h: hh }
    case 'bl':
      return { x: 0, y: hh + gap, w: hw, h: h - hh - gap }
    case 'br':
      return { x: hw + gap, y: hh + gap, w: w - hw - gap, h: h - hh - gap }
    case 'max':
    default:
      // An unknown slot (a newer client's) fills the area rather than
      // drawing nothing.
      return { x: 0, y: 0, w, h }
  }
}

/** A free rect's pixels: at least the smallest window (or the whole area
 *  when it is smaller), and always inside the area. */
export function rectPx(r: DesktopRect, w: number, h: number): Px {
  const pw = clamp(Math.round(r[2] * w), Math.min(DESKTOP_MIN_WINDOW_PX.w, w), w)
  const ph = clamp(Math.round(r[3] * h), Math.min(DESKTOP_MIN_WINDOW_PX.h, h), h)
  return { x: clamp(Math.round(r[0] * w), 0, w - pw), y: clamp(Math.round(r[1] * h), 0, h - ph), w: pw, h: ph }
}

/** Where a window is drawn in an area of `w`×`h`. */
export function windowPx(win: Pick<DesktopWindow, 'r' | 'slot'>, w: number, h: number): Px {
  return win.slot ? slotPx(win.slot, w, h) : rectPx(win.r, w, h)
}

/** Pixels back to the stored fractions (clamped as the daemon clamps). */
export function pxToRect(p: Px, w: number, h: number): DesktopRect {
  if (w <= 0 || h <= 0) return [0, 0, 1, 1]
  const min = DESKTOP_LIMITS.minFraction
  const round = (v: number): number => Math.round(v * 10_000) / 10_000
  return [round(clamp(p.x / w, 0, 1)), round(clamp(p.y / h, 0, 1)), round(clamp(p.w / w, min, 1)), round(clamp(p.h / h, min, 1))]
}

/** A window dragged by `dx`,`dy` from `start`: its title bar stays reachable
 *  (it never leaves the area's top or more than all but 80px sideways; a
 *  narrow window or area keeps what it has, so the range never turns over). */
export function movedPx(start: Px, dx: number, dy: number, w: number, h: number): Px {
  const keep = Math.max(0, Math.min(80, start.w, w))
  return { ...start, x: clamp(start.x + dx, keep - start.w, w - keep), y: clamp(start.y + dy, 0, Math.max(0, h - 28)) }
}

export type ResizeEdge = 'n' | 's' | 'e' | 'w' | 'ne' | 'nw' | 'se' | 'sw'

/** A window resized from `edge` by `dx`,`dy`: never below the smallest size,
 *  never past the area. */
export function resizedPx(start: Px, edge: ResizeEdge, dx: number, dy: number, w: number, h: number): Px {
  const minW = Math.min(DESKTOP_MIN_WINDOW_PX.w, w)
  const minH = Math.min(DESKTOP_MIN_WINDOW_PX.h, h)
  let { x, y, w: pw, h: ph } = start
  if (edge.includes('e')) pw = clamp(start.w + dx, minW, w - start.x)
  if (edge.includes('s')) ph = clamp(start.h + dy, minH, h - start.y)
  if (edge.includes('w')) {
    const right = start.x + start.w
    x = clamp(start.x + dx, 0, right - minW)
    pw = right - x
  }
  if (edge.includes('n')) {
    const bottom = start.y + start.h
    y = clamp(start.y + dy, 0, bottom - minH)
    ph = bottom - y
  }
  return { x, y, w: pw, h: ph }
}

/** A spot for a new window: the focused window's rect stepped by
 *  `DESKTOP_CASCADE_PX`; when that leaves the area, the first corner that
 *  doesn't start where the focused window starts; with nothing focused, a
 *  default spot. Never exactly on top of the focused window. */
export function cascadePx(focused: Px | null, w: number, h: number): Px {
  const size = {
    w: Math.min(w, Math.max(Math.min(DESKTOP_MIN_WINDOW_PX.w, w), Math.round(w * 0.55))),
    h: Math.min(h, Math.max(Math.min(DESKTOP_MIN_WINDOW_PX.h, h), Math.round(h * 0.65))),
  }
  if (!focused) return { x: Math.round(w * 0.06), y: Math.round(h * 0.06), ...size }
  const sized = { w: Math.min(focused.w, w), h: Math.min(focused.h, h) }
  const stepped = { x: focused.x + DESKTOP_CASCADE_PX, y: focused.y + DESKTOP_CASCADE_PX, ...sized }
  if (stepped.x + stepped.w <= w && stepped.y + stepped.h <= h) return stepped
  const corners: Px[] = [
    { x: 0, y: 0, ...sized },
    { x: w - sized.w, y: 0, ...sized },
    { x: 0, y: h - sized.h, ...sized },
    { x: w - sized.w, y: h - sized.h, ...sized },
  ]
  return corners.find((c) => c.x !== focused.x || c.y !== focused.y) ?? stepped
}

/** True when `a` is wholly inside the union of `over` (a cheap check: inside
 *  any one of them). */
export function coveredBy(a: Px, over: readonly Px[]): boolean {
  return over.some((o) => o.x <= a.x && o.y <= a.y && o.x + o.w >= a.x + a.w && o.y + o.h >= a.y + a.h)
}

/** True when `a` and `b` share any area. */
export function overlaps(a: Px, b: Px): boolean {
  return a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/** At most this many windows' terminals hold a GPU surface at once (the
 *  topmost visible ones); the rest draw with the DOM painter. */
export const DESKTOP_GL_SLOTS = 8
