// A box that takes the cursor by itself, a while after somebody asked for it (a
// ticket that loads first, a file that uploads), takes it only while that is still the last thing they
// did. Later, what they type next is meant for wherever they are by then, and
// Enter in such a box sends.

import { onTopOfScreen } from './key-door'

let done = 0
let pressed: EventTarget | null = null
let pressedAt = 0
const DOUBLE_CLICK_MS = 500
if (typeof window !== 'undefined') {
  window.addEventListener('pointerdown', (e) => {
    // The second press of a double click asks for the same again; later it is
    // something new they do.
    const now = performance.now()
    if (e.target !== pressed || now - pressedAt > DOUBLE_CLICK_MS) done++
    pressed = e.target
    pressedAt = now
  }, true)
  const key = (e: KeyboardEvent): void => {
    if (e.repeat || ['Shift', 'Control', 'Alt', 'Meta', 'CapsLock', 'AltGraph'].includes(e.key)) return
    done++
    pressed = null
  }
  // Keys typed into the sign-in screen count too: the person did that since.
  window.addEventListener('keydown', onTopOfScreen(key, () => document.activeElement), true)
}

/** Called as the person asks. What it returns says, later, whether they have done
 *  nothing since and the cursor is still where it was, or nowhere (or in `into`,
 *  the box it is for). What asked doesn't count: it is over by then, but for the
 *  key or button let go. */
export type StillAsked = (into?: Element | null) => boolean
export function stillAsked(): StillAsked {
  const then = done
  const at = typeof document === 'undefined' ? null : document.activeElement
  return (into) => {
    const now = document.activeElement
    return done === then && (now === at || now === null || now === document.body || now === into)
  }
}

/** The same for something just dropped: the page sees no press then, and the drop
 *  ends what was asked before it. */
export function askedByDrop(): StillAsked {
  done++
  pressed = null
  return stillAsked()
}
