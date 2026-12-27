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

/** Above a button, at its left edge, `gap` CSS px over `over`'s top (the
 *  button's own, or the box it sits in): where the menu's bottom edge
 *  stands. Open it with `{ above: true }`: the menu places itself by its own
 *  drawn height (at the window's top when there is no room). */
export function menuAbove(button: Element, gap: number, over: Element = button): MenuPoint {
  return { x: windowBox(button).left, y: windowBox(over).top - gap * appZoom() }
}

/** The same, in the middle over the button: open it with `{ above: true,
 *  centred: true }`. */
export function menuOver(button: Element, gap: number, over: Element = button): MenuPoint {
  const b = windowBox(button)
  return { x: (b.left + b.right) / 2, y: menuAbove(button, gap, over).y }
}

/** The message box a "+" sits in, for its menu to stand over it. */
export const COMPOSE_BOX = '[data-compose-box], [data-zen-compose-box]'
