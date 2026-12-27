// Where a menu opened from a button lands, at 100, 150 and 200 % and in both
// kinds of engine: the ones that report a box in window px, and WebKit 17 and
// 18, which report it in CSS px. The menu store holds CSS px, so the answer is
// the same every time.
import { expect } from 'vitest'
import { act } from '@testing-library/react'
import { useContextMenuStore, type ContextMenuItemDef } from '@/stores/context-menu'
import { applyAppZoomForOlderWebKitTest, applyAppZoomForTest, resetAppZoomForTest, setScreenRect } from './app-zoom'

/** The button's box as laid out (CSS px). */
export const BUTTON = { left: 400, top: 600, width: 40, height: 30 }

export const ZOOMED = [1, 1.5, 2].flatMap((zoom) => (['window px', 'CSS px'] as const).map((boxes) => ({ zoom, boxes })))

/** Zoom the page and lay `el` out at `box`, as that engine reports it. */
export function layOut(el: Element, { zoom, boxes }: (typeof ZOOMED)[number], box = BUTTON): void {
  if (boxes === 'CSS px') applyAppZoomForOlderWebKitTest(zoom)
  else applyAppZoomForTest(zoom)
  const k = boxes === 'CSS px' ? 1 : zoom
  setScreenRect(el, { left: box.left * k, top: box.top * k, width: box.width * k, height: box.height * k })
}

/** Open the menu from `button` at each, and say where it was. `above`: the
 *  distance from the button's top to the menu's, for these rows. */
export async function expectMenuAtItsButton(button: () => Element, open: () => unknown, above?: (items: readonly ContextMenuItemDef[]) => number): Promise<void> {
  const got: string[] = []
  const want: string[] = []
  try {
    for (const at of ZOOMED) {
      layOut(button(), at)
      await act(async () => void (await open()))
      const { isOpen, x, y, items } = useContextMenuStore.getState()
      const name = `${at.zoom * 100} %, boxes in ${at.boxes}`
      got.push(`${name}: ${isOpen ? `${Math.round(x)}, ${Math.round(y)}` : 'not open'}`)
      want.push(`${name}: ${BUTTON.left}, ${above ? BUTTON.top - above(items) : BUTTON.top + BUTTON.height}`)
      await act(async () => useContextMenuStore.getState().close())
    }
  } finally {
    resetAppZoomForTest()
  }
  expect(got).toEqual(want)
}
