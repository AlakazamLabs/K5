// Where a menu goes that opens from a button, not at the pointer. The shared
// menu's `show(x, y)` takes window px, as a pointer event gives them. A
// button's own box isn't always that: under the app zoom WebKit 17 and 18
// report it in CSS px (`boxScale`). These answer in window px in every engine,
// so nobody converts by hand, or twice.

import { appZoom, boxScale } from './app-zoom'

export interface MenuPoint {
  x: number
  y: number
}

/** An element's box in window px. */
export function windowBox(el: Element): { left: number; top: number; right: number; bottom: number } {
  const r = el.getBoundingClientRect()
  const k = appZoom() / boxScale()
  return { left: r.left * k, top: r.top * k, right: r.right * k, bottom: r.bottom * k }
}

/** Just under a button, at its left edge. */
export function menuBelow(button: Element): MenuPoint {
  const b = windowBox(button)
  return { x: b.left, y: b.bottom }
}

/** Above a button, at its left edge: for a menu `height` high, `gap` away
 *  (both CSS px); at the window's top when there is no room for all of it. */
export function menuAbove(button: Element, height: number, gap: number): MenuPoint {
  const b = windowBox(button)
  const zoom = appZoom()
  return { x: b.left, y: Math.max(4 * zoom, b.top - (height + gap) * zoom) }
}
