// A kept chat that isn't on screen is still in the document and laid out (components/AgentPane/pinnedChatPlace.ts).
// Its message box and its terminal would take the cursor like any other, and whoever is typing would be writing to an
// agent they can't see. Nothing may: not a key, a paste, an Enter, dictation or a press.
//
//   - What looks for something on screen leaves these chats out (`OFF_WINDOW_SELECTOR`).
//   - They are `inert`: Tab and VoiceOver walk past them, and they don't take the cursor.
//   - `inert` goes on just after the frame that hides a chat (it has the styles of everything in it worked out, about
//     12 ms), and an element that had the cursor keeps it under `inert`. So the gate below doesn't rely on it: the
//     cursor is put out of a chat that is out of sight the moment it gets there, whoever put it there, and any input
//     aimed at one is stopped before the app sees it.

/** On a kept chat that isn't on screen. */
export const PARKED_ATTR = 'data-pinned-chat-parked'
/** In the hidden host, or parked on the stage. */
export const OFF_WINDOW_SELECTOR = `[data-pinned-chat-hidden-host], [${PARKED_ATTR}]`

export const isOffWindow = (el: EventTarget | null): boolean => el instanceof Element && el.closest(OFF_WINDOW_SELECTOR) !== null

/** What a person does to the thing that has the cursor, or that they press. */
const INPUT_EVENTS = ['keydown', 'keypress', 'beforeinput', 'textInput', 'paste', 'cut', 'drop', 'compositionstart', 'pointerdown', 'mousedown', 'click', 'submit'] as const

/** Words being composed (an accent, Japanese) when the person left: the browser finishes them in the box they were
 *  begun in, on the way out. They were meant for it. */
const isFinishingWord = (e: Event): boolean => e.type === 'beforeinput' && /Composition/.test((e as InputEvent).inputType)

function putCursorOut(el: EventTarget | null): void {
  if (el instanceof HTMLElement || el instanceof SVGElement) el.blur()
  const active = document.activeElement
  if (active instanceof HTMLElement && isOffWindow(active)) active.blur()
}

function onFocusIn(e: FocusEvent): void {
  if (isOffWindow(e.target)) putCursorOut(e.target)
}

function onInput(e: Event): void {
  if (!isOffWindow(e.target) || isFinishingWord(e)) return
  e.preventDefault()
  e.stopImmediatePropagation()
  putCursorOut(e.target)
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
