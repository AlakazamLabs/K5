// A kept chat that isn't on screen is still in the document and laid out (components/AgentPane/pinnedChatPlace.ts).
// Its message box and its terminal would take the cursor like any other, and whoever is typing would be writing to an
// agent they can't see. Nothing may: not a key, a paste, an Enter, dictation or a press.
//
//   - What looks for something on screen leaves these chats out (`OFF_WINDOW_SELECTOR`).
//   - One parked on the stage is `visibility: hidden` in the step that takes it off the screen, and the cursor is put
//     out of it: Tab, VoiceOver and `focus()` pass it by from then on. (The hidden host is `inert`.)
//   - The gate below, for what neither stops. Dictation and words being composed go on in the box they were begun in,
//     also after it lost the cursor: what was written there when the person left stays, and the rest goes nowhere.
//   - The same for an agent's terminal or box that Settings (or Zen) hides. Opening one puts the cursor out, but a
//     terminal can take it back in the moment before it is drawn, and the browser leaves the cursor where it is as it
//     is hidden: what is typed in Settings' place would reach that agent. The key goes on to the page instead, as if
//     nothing had the cursor (Esc, ⌘W, ⌘1–9 work as ever), and the cursor is put out.

import { boxScale, cssViewport } from '@/lib/app-zoom'

/** On a kept chat that isn't on screen. */
export const PARKED_ATTR = 'data-pinned-chat-parked'
/** In the hidden host, or parked on the stage. */
export const OFF_WINDOW_SELECTOR = `[data-pinned-chat-hidden-host], [${PARKED_ATTR}]`

export const isOffWindow = (el: EventTarget | null): boolean => el instanceof Element && el.closest(OFF_WINDOW_SELECTOR) !== null

/** On screen, not only laid out: a kept chat parked out of the window is still laid out (a box, a size, client rects)
 *  20,000 px to the left. Drawn, inside the window, not in a parked chat (or room), an inert or aria-hidden part, and
 *  not hidden. For picking the one of several that a person can see; never asked on every frame. */
export function isOnScreen(el: Element | null): boolean {
  if (!el?.isConnected || isOffWindow(el) || el.closest('[inert], [aria-hidden="true"]')) return false
  const r = el.getBoundingClientRect()
  if (!(r.width > 0 && r.height > 0)) return false
  // In CSS px, both sides: the box as this engine reports it (window px, or CSS px in WebKit 17 and 18), the window
  // as a fixed box can use it.
  const s = boxScale()
  const vw = cssViewport()
  if (r.right / s <= 0 || r.bottom / s <= 0 || r.left / s >= vw.width || r.top / s >= vw.height) return false
  return getComputedStyle(el).visibility !== 'hidden'
}

/** What hides the room, as covered-room-focus.ts says: 'settings', 'zen', a page's name, or null. */
let cover: string | null = null
export function noteRoomCover(page: string | null): void {
  cover = page
}
const AGENT_FIELD = '[data-retained-chat], [data-terminal-container], [data-compose-bar]'
/** An agent's terminal or message box under Settings or Zen, which don't draw the room. Asked of what is aimed at an
 *  agent while one of them is open, so the key path is never asked to work out styles otherwise. */
const hidden = (el: EventTarget | null): el is HTMLElement =>
  (cover === 'settings' || cover === 'zen') && el instanceof HTMLElement && el.closest(AGENT_FIELD) !== null &&
  typeof el.checkVisibility === 'function' && !el.checkVisibility()

/** What a person does to the thing that has the cursor, or that they press, and what the browser writes for them. */
const INPUT_EVENTS = ['keydown', 'keypress', 'beforeinput', 'input', 'textInput', 'paste', 'cut', 'drop', 'compositionstart', 'compositionupdate', 'compositionend', 'pointerdown', 'mousedown', 'click', 'submit'] as const

type Box = HTMLTextAreaElement | HTMLInputElement
const isBox = (el: EventTarget | null): el is Box => el instanceof HTMLTextAreaElement || el instanceof HTMLInputElement
/** What a box held before the browser wrote in it: some of what it writes can't be refused (`cancelable: false`).
 *  For that one write: kept longer, it would put an old draft over a newer one. */
const before = new WeakMap<Box, string>()

function putCursorOut(el: EventTarget | null): void {
  if (el instanceof HTMLElement || el instanceof SVGElement) el.blur()
  const active = document.activeElement
  if (active instanceof HTMLElement && isOffWindow(active)) active.blur()
}

function onFocusIn(e: FocusEvent): void {
  if (isOffWindow(e.target)) putCursorOut(e.target)
  else if (isBox(e.target)) before.delete(e.target)
}

function onInput(e: Event): void {
  const el = e.target
  const covered = !isOffWindow(el) && hidden(el)
  if (!covered && !isOffWindow(el)) return
  e.preventDefault()
  e.stopImmediatePropagation()
  if (isBox(el)) {
    if (el.hasAttribute('data-k2-shadow-input')) {
      // A terminal's box holds only what is on its way to the terminal: the next key there would send it along. (What
      // is said last isn't always followed by an `input`.)
      if (['input', 'compositionupdate', 'compositionend'].includes(e.type)) el.value = ''
    } else if (e.type === 'beforeinput') before.set(el, el.value)
    else if (e.type === 'input') {
      const held = before.get(el)
      before.delete(el)
      if (held !== undefined) el.value = held
    }
  }
  putCursorOut(el)
  if (covered && e instanceof KeyboardEvent && e.type === 'keydown') document.body.dispatchEvent(new KeyboardEvent('keydown', e))
}

let guards = 0
/** Close the gate. Returns the opening; the last one out opens it. */
export function guardOffWindowChats(): () => void {
  if (guards++ === 0) {
    window.addEventListener('focusin', onFocusIn, true)
    for (const type of INPUT_EVENTS) window.addEventListener(type, onInput, true)
  }
  return () => {
    if (--guards > 0) return
    window.removeEventListener('focusin', onFocusIn, true)
    for (const type of INPUT_EVENTS) window.removeEventListener(type, onInput, true)
  }
}
