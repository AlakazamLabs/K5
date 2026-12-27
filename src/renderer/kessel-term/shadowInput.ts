// What the terminal's hidden text box passes on that isn't a key: dictation, words being composed (an accent,
// Japanese), and text other software writes into the box. Keys have their own handler (TerminalPane `onKey`), which
// leaves the box empty.

/** Words being composed. Kept by the pane: the handlers are bound again while it reconnects. */
export interface Composing {
  on: boolean
  /** How many characters of them are in the terminal already. */
  written: number
}

export const notComposing = (): Composing => ({ on: false, written: 0 })

/** Returns the cleanup. `send` writes to the terminal; `toBottom` brings its last line into view. */
export function bindShadowInput(el: HTMLTextAreaElement, composing: Composing, send: (text: string) => void, toBottom: () => void): () => void {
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
      toBottom()
      send(text)
      el.value = ''
    },
    compositionstart: (): void => {
      composing.on = true
      composing.written = 0
    },
    // Dictation delivers the whole best guess each time, not what was added: "Hello", "Hello world", "Hello world, how".
    // The last one is taken back with DELs and the new one written, so the words are at the prompt as they are spoken.
    // (\x7f is what readline and the agents' own prompts take as "delete"; \x08 is help in some.)
    compositionupdate: (e: CompositionEvent): void => {
      if (!composing.on) return
      const text = e.data ?? ''
      if (composing.written > 0) send('\x7f'.repeat(composing.written))
      if (text.length > 0) send(text)
      // Characters as seen, not utf-16: one DEL each.
      composing.written = [...text].length
    },
    // The last word on it: dictation corrects itself as it stops ("their" to "there").
    compositionend: (e: CompositionEvent): void => {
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
      if (composing.written > 0) send('\x7f'.repeat(composing.written))
      if (committed) {
        toBottom()
        send(committed)
      }
      composing.written = 0
      el.value = ''
    },
    // Nothing composed outlives the cursor leaving. Its end never came if the person switched to another agent
    // meanwhile (lib/off-window-chat.ts): keys would be taken for part of it for good.
    focus: (): void => {
      composing.on = false
      composing.written = 0
      el.value = ''
    },
  }
  for (const [type, fn] of Object.entries(on)) el.addEventListener(type, fn as EventListener)
  return () => {
    for (const [type, fn] of Object.entries(on)) el.removeEventListener(type, fn as EventListener)
  }
}
