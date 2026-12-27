// What the terminal's hidden text box passes on that isn't a key: dictation, words being composed (an accent,
// Japanese), and text other software writes into the box. Keys have their own handler (TerminalPane `onKey`), which
// leaves the box empty.

import { isOffWindow } from '@/lib/off-window-chat'

/** Words being composed. Kept by the pane: the handlers are bound again while it reconnects. */
export interface Composing {
  on: boolean
  /** How many characters of them are in the terminal already. */
  written: number
  /** The box got the cursor again in the middle of them (`on` is off, so keys work at once): their next guess or
   *  their end carries on from the `written` characters. Their next start, a key or other text ends it. */
  paused: boolean
}

export const notComposing = (): Composing => ({ on: false, written: 0, paused: false })

/** The pane lets go of the words being composed (its gate shut or opened, its chat left): nothing more of them is
 *  sent, and nothing written is taken back. */
export function dropComposing(c: Composing): void {
  c.on = false
  c.written = 0
  c.paused = false
}

/** How a send treats words being composed. Only what puts no text at the prompt and moves no cursor there keeps them
 *  (wheel notches, pointer movement and the release of a drag reported to the program); everything else ends them. */
export interface SendOptions {
  keepsComposing?: true
}
export const KEEPS_COMPOSING: SendOptions = { keepsComposing: true }

/** Depth of the sends words being composed make themselves (their guesses, their end, the DELs before them). */
let ownSends = 0

/** Asked by every send to the terminal. Anything else sent (a key, a paste, a drop, the message box, Clear, a click)
 *  ends words being composed or paused there, as written: their late guess or end would delete what was just sent. */
export function otherSend(c: Composing, opts?: SendOptions): void {
  if (ownSends > 0 || opts?.keepsComposing) return
  if (c.on || c.paused) dropComposing(c)
}

/** Held by the system, not a key of the person's: an input method's own keys, and modifiers alone. */
const notAKey = (e: KeyboardEvent): boolean =>
  e.isComposing || e.keyCode === 229 || ['Process', 'Dead', 'Shift', 'Control', 'Alt', 'Meta', 'CapsLock', 'Fn'].includes(e.key)

/** Drawn at all (an agent's terminal under Settings or Zen isn't). */
const drawn = (el: HTMLElement): boolean => typeof el.checkVisibility !== 'function' || el.checkVisibility()

/** Returns the cleanup. `send` writes to the terminal; `toBottom` brings its last line into view. */
export function bindShadowInput(el: HTMLTextAreaElement, composing: Composing, send: (text: string) => void, toBottom: () => void): () => void {
  // The words' own sends: they never end the words (`otherSend`).
  const own = (text: string): void => {
    ownSends++
    try {
      send(text)
    } finally {
      ownSends--
    }
  }
  // The trailing input of a composition that ended after the pane let go
  // of it (an orphan end): its own words, sent by nothing.
  let orphan: string | null = null
  const on = {
    input: (e: Event): void => {
      const trailing = orphan
      orphan = null
      const type = (e as InputEvent).inputType ?? ''
      if (trailing !== null && (/Composition/.test(type) || el.value === trailing)) {
        el.value = ''
        return
      }
      if (composing.on) return
      // Words of a composition with none going on (it ended, or the pane let
      // go of it): its end sends what it commits; such an input, before or
      // after that end, sends nothing.
      if ((e as InputEvent).isComposing || /Composition/.test(type)) {
        el.value = ''
        return
      }
      const text = el.value
      if (text.length === 0) return
      // Other text at the prompt: taking the paused words back now would delete it.
      if (composing.paused) dropComposing(composing)
      toBottom()
      send(text)
      el.value = ''
    },
    compositionstart: (): void => {
      composing.on = true
      composing.written = 0
      composing.paused = false
    },
    // Dictation delivers the whole best guess each time, not what was added: "Hello", "Hello world", "Hello world, how".
    // The last one is taken back with DELs and the new one written, so the words are at the prompt as they are spoken.
    // (\x7f is what readline and the agents' own prompts take as "delete"; \x08 is help in some.)
    compositionupdate: (e: CompositionEvent): void => {
      if (composing.paused) {
        composing.paused = false
        composing.on = true
      }
      if (!composing.on) return
      const text = e.data ?? ''
      if (composing.written > 0) own('\x7f'.repeat(composing.written))
      if (text.length > 0) own(text)
      // Characters as seen, not utf-16: one DEL each.
      composing.written = [...text].length
    },
    // The last word on it: dictation corrects itself as it stops ("their" to "there").
    compositionend: (e: CompositionEvent): void => {
      if (composing.paused) {
        composing.paused = false
        composing.on = true
      }
      if (!composing.on) {
        // Ended after the pane let go of it (the gate shut, the cursor
        // moved): nothing of it is sent, now or by the input after it.
        el.value = ''
        orphan = e.data ?? ''
        setTimeout(() => {
          orphan = null
        }, 0)
        return
      }
      composing.on = false
      const committed = e.data ?? ''
      if (composing.written > 0) own('\x7f'.repeat(composing.written))
      if (committed) {
        toBottom()
        own(committed)
      }
      composing.written = 0
      el.value = ''
    },
    // The cursor back in the middle of words being composed: they pause, and keys work at once, since their end may
    // never come (the person switched to another agent meanwhile, lib/off-window-chat.ts: keys would be taken for
    // part of them for good). If it comes, or a next guess, they carry on where they were: nothing lost, nothing
    // twice.
    focus: (): void => {
      if (composing.on) {
        composing.on = false
        composing.paused = true
      }
      el.value = ''
    },
    // Out of a chat that left the screen, or out of sight under Settings or Zen: what is said there from now on goes
    // nowhere (the gate in lib/off-window-chat.ts swallows it), so the words end here, as written.
    blur: (): void => {
      if (isOffWindow(el) || !drawn(el)) dropComposing(composing)
    },
    // A key of the person's while paused: the words' end, if it still came, would delete what the key wrote.
    keydown: (e: KeyboardEvent): void => {
      if (composing.paused && !notAKey(e)) dropComposing(composing)
    },
  }
  for (const [type, fn] of Object.entries(on)) el.addEventListener(type, fn as EventListener)
  return () => {
    for (const [type, fn] of Object.entries(on)) el.removeEventListener(type, fn as EventListener)
  }
}
