// @vitest-environment jsdom
//
// The right-click menu under the app zoom: it is stored in CSS px, and its
// clamp compared it with innerWidth/innerHeight, which are window px. At
// 150 % a menu opened near the right or bottom edge was let through and
// drawn past the window.
import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render } from '@testing-library/react'
import ContextMenu from './ContextMenu'
import { useContextMenuStore } from '@/stores/context-menu'
import { applyAppZoomForOlderWebKitTest, applyAppZoomForTest, onScreen, resetAppZoomForTest, setWindowSize } from '@/test-utils/app-zoom'

const WIN = { width: 1000, height: 800 }
/** The menu's CSS size. */
const MENU = { width: 200, height: 160 }

afterEach(() => {
  act(() => useContextMenuStore.getState().close())
  cleanup()
  vi.restoreAllMocks()
  resetAppZoomForTest()
  setWindowSize(1024, 768)
})

/** The menu's box: the panel, or the float wrapper that holds it (the cut
 *  edge). Both measure the same size. */
function isMenuBox(el: HTMLElement): boolean {
  return el.hasAttribute('data-context-menu') || el.querySelector(':scope > [data-context-menu]') !== null
}

/** The element the menu is placed by: the panel itself or the nearest
 *  ancestor of it with position: fixed (the float wrapper). */
function placedBox(panel: HTMLElement): HTMLElement {
  for (let el: HTMLElement | null = panel; el; el = el.parentElement) {
    if (el.style.position === 'fixed') return el
  }
  throw new Error('the context menu has no fixed box')
}

/** How the engine reports a box under the app zoom. */
type Boxes = 'window px' | 'CSS px'

function openAt(
  z: number,
  client: { x: number; y: number },
  bounds?: { left: number; top: number; right: number; bottom: number; inset?: number },
  above?: true,
  boxes: Boxes = 'window px',
): HTMLElement {
  setWindowSize(WIN.width, WIN.height)
  if (boxes === 'CSS px') applyAppZoomForOlderWebKitTest(z)
  else applyAppZoomForTest(z)
  // jsdom has no layout: the menu measures MENU drawn at zoom z, as this
  // engine reports a box (WebKit 17 and 18: in CSS px).
  const k = boxes === 'CSS px' ? 1 : z
  const real = HTMLElement.prototype.getBoundingClientRect
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    if (!isMenuBox(this)) return real.call(this)
    const r = { left: 0, top: 0, x: 0, y: 0, width: MENU.width * k, height: MENU.height * k, right: MENU.width * k, bottom: MENU.height * k }
    return { ...r, toJSON: () => r } as DOMRect
  })
  render(<ContextMenu />)
  act(() => {
    void useContextMenuStore.getState().show(client.x, client.y, [{ id: 'a', label: 'Copy' }], bounds || above ? { ...(bounds ? { bounds } : {}), ...(above ? { above } : {}) } : undefined)
  })
  const panel = document.querySelector('[data-context-menu]')
  if (!(panel instanceof HTMLElement)) throw new Error('no open context menu')
  return placedBox(panel)
}

describe('ContextMenu under the app zoom', () => {
  for (const boxes of ['window px', 'CSS px'] as const)
  for (const z of [1, 1.25, 1.5]) {
    const at = `at ${z * 100}%, boxes in ${boxes}`
    it(`guard: ${at}: told its bottom edge stands at y, it stands there by its own drawn height, placed before it is painted`, () => {
      const menu = openAt(z, { x: 300, y: 400 * z }, undefined, true, boxes)
      const box = onScreen(menu, MENU, z)
      expect(box.left).toBeCloseTo(300, 5)
      expect(box.bottom).toBeCloseTo(400 * z, 5)
    })

    it(`guard: ${at}: with no room above for all of it, at the window's top, never outside`, () => {
      const menu = openAt(z, { x: 300, y: 60 * z }, undefined, true, boxes)
      const box = onScreen(menu, MENU, z)
      expect(box.top).toBeCloseTo(4 * z, 5)
    })

    it(`${at}: opens at the pointer`, () => {
      const menu = openAt(z, { x: 300, y: 200 }, undefined, undefined, boxes)
      const box = onScreen(menu, MENU, z)
      expect(box.left).toBeCloseTo(300, 5)
      expect(box.top).toBeCloseTo(200, 5)
    })

    it(`${at}: near the bottom-right corner it stays inside the window, at its own size`, () => {
      const menu = openAt(z, { x: WIN.width - 50, y: WIN.height - 40 }, undefined, undefined, boxes)
      const box = onScreen(menu, MENU, z)
      expect(box.right).toBeCloseTo(WIN.width - 4 * z, 5)
      expect(box.bottom).toBeCloseTo(WIN.height - 4 * z, 5)
    })
  }
})

describe('ContextMenu inside a pane', () => {
  for (const z of [1, 1.5]) {
    it(`at ${z * 100}%: a menu opened near a pane's right edge keeps inside it, at its inset`, () => {
      // A pane at window px 300..700; the pointer 20px from its right edge.
      const pane = { left: 300, top: 0, right: 700, bottom: 700, inset: 12 }
      const menu = openAt(z, { x: 680, y: 200 }, pane)
      const box = onScreen(menu, MENU, z)
      expect(box.right).toBeLessThanOrEqual(700 - 12 * z + 0.01)
      expect(box.left).toBeGreaterThanOrEqual(300 + 12 * z - 0.01)
    })
  }
})
