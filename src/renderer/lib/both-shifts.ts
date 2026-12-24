// Both Shift keys pressed together opens Send feedback.
//
// The chord fires once when the second Shift goes down while the first is
// still held and no other key was pressed in between, so Shift+typing,
// one-handed Shift and key repeat never trigger it. A system shortcut can
// swallow the releases (macOS takes Cmd+Shift+4 for a screenshot, and the
// page may see only Cmd and Shift go down), so a Shift pressed with
// Cmd, Ctrl or Alt is never half of the chord, and the two presses must come
// within BOTH_SHIFTS_MS. It listens in the
// capture phase on the window, so a focused terminal or editor can't
// swallow it, and it never prevents the keys' default behaviour.

type Side = 'ShiftLeft' | 'ShiftRight'

/** The second Shift must follow the first within this long. */
export const BOTH_SHIFTS_MS = 500

/** The chord's state machine, kept pure for tests. */
export class BothShiftsDetector {
  private held = new Set<Side>()
  private spoiled = false
  private fired = false
  /** When a Shift last went down. */
  private lastAt = 0

  /** A key went down (`modified`: with Cmd, Ctrl or Alt held). True when
   *  this press completes the chord. */
  down(code: string, { repeat = false, modified = false, at = Date.now() } = {}): boolean {
    if (code !== 'ShiftLeft' && code !== 'ShiftRight') {
      // Any other key while a Shift is held means the person is typing.
      if (this.held.size > 0) this.spoiled = true
      return false
    }
    if (repeat) return false
    // Too long after the last press (its release may never have come): this
    // one starts over.
    if (at - this.lastAt > BOTH_SHIFTS_MS) this.reset()
    if (this.held.has(code)) return false
    this.lastAt = at
    this.held.add(code)
    if (modified) this.spoiled = true
    if (this.held.size === 2 && !this.spoiled && !this.fired) {
      this.fired = true
      return true
    }
    return false
  }

  /** A key came up (`shiftHeld`: a Shift is still down). */
  up(code: string, shiftHeld = true): void {
    if (code !== 'ShiftLeft' && code !== 'ShiftRight') return
    this.held.delete(code)
    if (this.held.size === 0 || !shiftHeld) this.reset()
  }

  /** Forget what was held (the window lost focus). */
  reset(): void {
    this.held.clear()
    this.spoiled = false
    this.fired = false
  }
}

/** Listen on `target` and call `onChord` each time both Shifts go down
 *  together. Returns the cleanup. */
export function installBothShifts(onChord: () => void, target: Window = window): () => void {
  const d = new BothShiftsDetector()
  const onDown = (e: KeyboardEvent): void => {
    if (d.down(e.code, { repeat: e.repeat, modified: e.metaKey || e.ctrlKey || e.altKey })) onChord()
  }
  const onUp = (e: KeyboardEvent): void => d.up(e.code, e.shiftKey)
  const onBlur = (): void => d.reset()
  target.addEventListener('keydown', onDown, true)
  target.addEventListener('keyup', onUp, true)
  target.addEventListener('blur', onBlur)
  return () => {
    target.removeEventListener('keydown', onDown, true)
    target.removeEventListener('keyup', onUp, true)
    target.removeEventListener('blur', onBlur)
  }
}
