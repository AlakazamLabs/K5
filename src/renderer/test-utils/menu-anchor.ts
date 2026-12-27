// Where a menu opened from a button lands, at 100, 150 and 200 % and in both
// kinds of engine: the ones that report a box in window px, and WebKit 17 and
// 18, which report it in CSS px. The menu store holds CSS px, so the answer is
// the same every time.
import { expect } from 'vitest'
import { act } from '@testing-library/react'
import { useContextMenuStore } from '@/stores/context-menu'
import { applyAppZoomForOlderWebKitTest, applyAppZoomForTest, resetAppZoomForTest, setScreenRect } from './app-zoom'

/** The button's box as laid out (CSS px). */
export const BUTTON = { left: 400, top: 600, width: 40, height: 30 }
/** The box a button sits in (a message box), its top above the button's. */
export const BOX = { left: 392, top: 590, width: 600, height: 48 }

export const ZOOMED = [1, 1.5, 2].flatMap((zoom) => (['window px', 'CSS px'] as const).map((boxes) => ({ zoom, boxes })))

/** Zoom the page and lay `el` out at `box`, as that engine reports it. */
export function layOut(el: Element, { zoom, boxes }: (typeof ZOOMED)[number], box = BUTTON): void {
  if (boxes === 'CSS px') applyAppZoomForOlderWebKitTest(zoom)
  else applyAppZoomForTest(zoom)
  const k = boxes === 'CSS px' ? 1 : zoom
  setScreenRect(el, { left: box.left * k, top: box.top * k, width: box.width * k, height: box.height * k })
}

/** Open the menu from `button` at each, and say where it was. `above`: it
 *  opens above the button, its bottom edge this many CSS px over the
 *  button's top, or over the top of `box` (the box it sits in), when given
 *  (the menu places itself by its drawn height). */
export async function expectMenuAtItsButton(button: () => Element, open: () => unknown, above?: number, box?: () => Element): Promise<void> {
  const got: string[] = []
  const want: string[] = []
  try {
    for (const at of ZOOMED) {
      if (box) layOut(box(), at, BOX)
      layOut(button(), at)
      await act(async () => void (await open()))
      const s = useContextMenuStore.getState()
      const name = `${at.zoom * 100} %, boxes in ${at.boxes}`
      got.push(`${name}: ${s.isOpen ? `${Math.round(s.x)}, ${Math.round(s.y)}${s.above ? ', its bottom edge' : ''}` : 'not open'}`)
      want.push(`${name}: ${BUTTON.left}, ${above !== undefined ? `${(box ? BOX.top : BUTTON.top) - above}, its bottom edge` : BUTTON.top + BUTTON.height}`)
      await act(async () => useContextMenuStore.getState().close())
    }
  } finally {
    resetAppZoomForTest()
  }
  expect(got).toEqual(want)
}
