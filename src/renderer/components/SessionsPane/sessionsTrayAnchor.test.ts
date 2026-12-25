// @vitest-environment jsdom
// Which header's Sessions button the tray hangs from. Every header that draws
// the button registers it; the main session's stays registered while a
// sidecar is shown, its kept chat parked on the stage out of the window
// (laid out, 20,000 px to the left). The tray hangs from the one on screen,
// else from where it last hung, else from the window's top right: never from
// a far-off button, which would put it at the window's left edge over Home.
// (jsdom has no layout: the boxes are given. The real-browser check is
// sessions-tray-place.chromium.wktest.ts.)

import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { dockAnchor, dockKey, registerDockAnchor } from '@/stores/sessions-dock'
import { trayAnchorEdges } from './useDockMeasure'
import { trayPlace } from './SessionsTray'
import { isOnScreen, PARKED_ATTR } from '@/lib/off-window-chat'
import { PANE_GAP } from '@/lib/sessions-dock-layout'
import { cssViewport } from '@/lib/app-zoom'
import { applyAppZoomForOlderWebKitTest, applyAppZoomForTest, resetAppZoomForTest } from '@/test-utils/app-zoom'

type R = { left: number; top: number; right: number; bottom: number }

function box(el: Element, r: R | null): void {
  const w = r ?? { left: 0, top: 0, right: 0, bottom: 0 }
  el.getBoundingClientRect = () => ({ ...w, width: w.right - w.left, height: w.bottom - w.top, x: w.left, y: w.top, toJSON: () => w }) as DOMRect
}

/** A header's Sessions button, in `parent`, registered for `key`. */
function button(key: string, parent: HTMLElement, r: R | null): HTMLButtonElement {
  const b = document.createElement('button')
  b.setAttribute('data-sessions-button', '')
  parent.appendChild(b)
  box(b, r)
  offs.push(registerDockAnchor(key, b))
  return b
}

const offs: (() => void)[] = []
const KEY = dockKey('local', 'ws')
/** Right of a 1024px window's header, under the 44px header row. */
const AT: R = { left: 960, top: 14, right: 1012, bottom: 38 }
/** The same header in a kept chat parked out of the window. */
const AWAY: R = { left: AT.left - 20000, top: AT.top, right: AT.right - 20000, bottom: AT.bottom }

function el(attrs: Record<string, string> = {}, parent: HTMLElement = document.body): HTMLElement {
  const d = document.createElement('div')
  for (const [k, v] of Object.entries(attrs)) d.setAttribute(k, v)
  parent.appendChild(d)
  return d
}

/** The Chat tab's column: the main session's kept chat on the stage, the
 *  Chat tab's own body, and a sidecar's body. */
function column(): { chat: HTMLElement; sidecarBody: HTMLElement } {
  const stage = el({ 'data-pinned-chat-stage': '' })
  const chat = el({ 'data-retained-chat': '' }, stage)
  const sidecarBody = el({ 'data-tab-id': 'sidecar', 'data-sessions-swapped': '' })
  return { chat, sidecarBody }
}
const park = (chat: HTMLElement): void => chat.setAttribute(PARKED_ATTR, '')

let innerWidth = 0
beforeEach(() => {
  innerWidth = window.innerWidth
  Object.defineProperty(window, 'innerWidth', { value: 1024, configurable: true, writable: true })
  Object.defineProperty(window, 'innerHeight', { value: 768, configurable: true, writable: true })
})
afterEach(() => {
  resetAppZoomForTest()
  for (const off of offs.splice(0)) off()
  document.body.innerHTML = ''
  Object.defineProperty(window, 'innerWidth', { value: innerWidth, configurable: true, writable: true })
})

describe('the tray hangs from the Sessions button on screen', () => {
  it('a sidecar shown in the Chat tab: its button, not the main session’s parked one registered first', () => {
    const { chat, sidecarBody } = column()
    button(KEY, chat, AWAY)
    park(chat)
    const shown = button(KEY, sidecarBody, AT)
    expect(dockAnchor(KEY)).toBe(shown)
    const place = trayPlace(trayAnchorEdges(KEY, dockAnchor(KEY)))
    expect(place).toEqual({ top: `${AT.bottom + PANE_GAP}px`, left: `${AT.right - 240}px` })
  })

  it('back to the main session with the tray open: the main button (the sidecar’s body is display:none)', () => {
    const { chat, sidecarBody } = column()
    const main = button(KEY, chat, AT)
    button(KEY, sidecarBody, null)
    sidecarBody.style.display = 'none'
    expect(dockAnchor(KEY)).toBe(main)
    // Focus goes back to the button the tray closed to: the one on screen.
    dockAnchor(KEY)?.focus()
    expect(document.activeElement).toBe(main)
  })

  it('opened while swapping (no header on screen for a moment): where it last hung, never at the left edge', () => {
    const k = dockKey('local', 'swap')
    const { chat, sidecarBody } = column()
    const main = button(k, chat, AT)
    expect(trayAnchorEdges(k, dockAnchor(k))).toEqual({ right: AT.right, bottom: AT.bottom })
    // The main chat parks before the sidecar's header is drawn.
    box(main, AWAY)
    park(chat)
    button(k, sidecarBody, null)
    expect(dockAnchor(k)).toBeNull()
    const place = trayPlace(trayAnchorEdges(k, dockAnchor(k)))
    expect(place.left).toBe(`${AT.right - 240}px`)
  })

  it('a narrow window: the button on screen, and with none ever seen, the window’s top right', () => {
    Object.defineProperty(window, 'innerWidth', { value: 500, configurable: true, writable: true })
    const k = dockKey('local', 'narrow')
    expect(trayAnchorEdges(k, dockAnchor(k))).toEqual({ right: 500 - PANE_GAP, bottom: 48 })
    const { chat, sidecarBody } = column()
    button(k, chat, { left: -19560, top: 14, right: -19512, bottom: 38 })
    park(chat)
    const shown = button(k, sidecarBody, { left: 436, top: 14, right: 488, bottom: 38 })
    expect(dockAnchor(k)).toBe(shown)
    expect(trayPlace(trayAnchorEdges(k, dockAnchor(k))).left).toBe(`${488 - 240}px`)
  })

  it('Desktop mode’s Chat window: its header’s button; a covered (inert) window’s is not on screen', () => {
    const k = dockKey('local', 'desk')
    const { chat } = column()
    button(k, chat, AWAY)
    park(chat)
    const frame = el({ 'data-desktop-window': 'chat' })
    const body = el({ 'data-desktop-chat-body': '' }, frame)
    const shown = button(k, body, { left: 700, top: 120, right: 752, bottom: 144 })
    expect(dockAnchor(k)).toBe(shown)
    frame.setAttribute('inert', '')
    expect(dockAnchor(k)).toBeNull()
  })

  it('Home beside a remote server: a parked room’s button (aria-hidden, hidden) is never the one on screen', () => {
    const k = dockKey('remote-a', 'ws')
    const parking = el({ 'data-home-rooms-parking': '', 'aria-hidden': 'true' })
    parking.style.visibility = 'hidden'
    button(k, parking, AT)
    expect(dockAnchor(k)).toBeNull()
    const room = el({ 'data-home-room': 'remote-a' })
    const shown = button(k, room, { left: 600, top: 60, right: 652, bottom: 84 })
    expect(dockAnchor(k)).toBe(shown)
    // Another room's dock is its own.
    expect(dockAnchor(dockKey('remote-b', 'ws'))).toBeNull()
  })
})

describe('on screen under the app zoom, in both kinds of engine', () => {
  // A 1000x700 window. The engine reports a box in window px (Chromium,
  // WebKit 26 and later) or in CSS px (WebKit 17 and 18).
  const KINDS = [
    { kind: 'window px', zoom: applyAppZoomForTest, scale: (z: number) => z },
    { kind: 'CSS px', zoom: applyAppZoomForOlderWebKitTest, scale: () => 1 },
  ]
  for (const z of [0.8, 1.25])
    for (const k of KINDS)
      it(`at ${z * 100}%, boxes in ${k.kind}: a button by the right edge is on screen, one just past it is not`, () => {
        Object.defineProperty(window, 'innerWidth', { value: 1000, configurable: true, writable: true })
        Object.defineProperty(window, 'innerHeight', { value: 700, configurable: true, writable: true })
        k.zoom(z)
        const vw = cssViewport().width
        const s = k.scale(z)
        const at = (left: number): HTMLButtonElement => {
          const b = document.createElement('button')
          document.body.appendChild(b)
          box(b, { left: left * s, top: 14 * s, right: (left + 40) * s, bottom: 38 * s })
          return b
        }
        expect(isOnScreen(at(vw - PANE_GAP - 40))).toBe(true)
        expect(isOnScreen(at(vw + 10))).toBe(false)
      })
})

it('the last place, after the window got narrower with no button on screen: still under its right edge', () => {
  Object.defineProperty(window, 'innerWidth', { value: 1200, configurable: true, writable: true })
  const k = dockKey('local', 'narrower')
  const b = button(k, document.body, { left: 1136, top: 14, right: 1188, bottom: 38 })
  expect(trayAnchorEdges(k, dockAnchor(k))).toEqual({ right: 1188, bottom: 38 })
  box(b, null)
  Object.defineProperty(window, 'innerWidth', { value: 800, configurable: true, writable: true })
  expect(dockAnchor(k)).toBeNull()
  expect(trayAnchorEdges(k, null)).toEqual({ right: 800 - PANE_GAP, bottom: 38 })
})
