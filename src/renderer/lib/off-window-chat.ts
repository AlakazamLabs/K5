// A kept chat that isn't on screen is still in the document and laid out (components/AgentPane/pinnedChatPlace.ts).
// Its message box and its terminal would take the cursor like any other, and whoever is typing would be writing to an
// agent they can't see. Nothing may: not a key, a paste, an Enter, dictation or a press.
//
//   - What looks for something on screen leaves these chats out (`OFF_WINDOW_SELECTOR`).
//   - One parked on the stage is `visibility: hidden` in the step that takes it off the screen, and the cursor is put
//     out of it: Tab, VoiceOver and `focus()` pass it by from then on. (The hidden host is `inert`.)
//   - The gate below, for what neither stops. Dictation and words being composed go on in the box they were begun in,
//     also after it lost the cursor: what was written there when the person left stays, and the rest goes nowhere.

/** On a kept chat that isn't on screen. */
export const PARKED_ATTR = 'data-pinned-chat-parked'
/** In the hidden host, or parked on the stage. */
export const OFF_WINDOW_SELECTOR = `[data-pinned-chat-hidden-host], [${PARKED_ATTR}]`

export const isOffWindow = (el: EventTarget | null): boolean => el instanceof Element && el.closest(OFF_WINDOW_SELECTOR) !== null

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
  if (!isOffWindow(el)) return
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
