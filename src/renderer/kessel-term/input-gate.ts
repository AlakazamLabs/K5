// The terminal pane's gate (`takesInput`): its refs, its number, what it
// empties when it changes, and the size held while the pane is only looked
// at. `sendInput` asks `takesInputRef` first (TerminalPane).

import { useEffect, useLayoutEffect, useRef, type MutableRefObject } from 'react'
import { dropComposing, type Composing } from './shadowInput'

export interface InputGateRefs {
  /** `takesInput`, as of this render: the gate every send of the person's asks. */
  takesInputRef: MutableRefObject<boolean>
  /** The gate's number: one more at every opening and every shutting.
   *  Whatever starts asynchronously (a paste reading the clipboard, a drop
   *  uploading, the menu) takes it along and sends only if it is still the
   *  same, so nothing begun before a new question lands in it. */
  gateEpochRef: MutableRefObject<number>
  /** A picture only looked at (`pictureWhenShut`, not sized on show yet):
   *  the session keeps its size. No resize, and no size on a claim, from
   *  this pane, as of this render. */
  holdSizeRef: MutableRefObject<boolean>
  /** A picture pane (`pictureWhenShut`): it claims the session's size
   *  exactly while `claimHeldRef` says the person's choice stands. */
  pictureRef: MutableRefObject<boolean>
  claimHeldRef: MutableRefObject<boolean>
  /** The claim of the choice standing now has been made (once, when it
   *  was ready): from then on it is held, until the choice ends. */
  claimStartedRef: MutableRefObject<boolean>
}

/** The gate's refs, kept in step during render (never an effect: they hold
 *  from the first render). Shut, nothing kept for a reconnect goes out later. */
export function useInputGateRefs(
  takesInput: boolean,
  pictureWhenShut: boolean,
  syncSizeOnShow: boolean,
  pendingInputRef: MutableRefObject<unknown>,
  claimHeld: boolean | undefined,
): InputGateRefs {
  const takesInputRef = useRef(takesInput)
  const gateEpochRef = useRef(0)
  if (takesInputRef.current !== takesInput) gateEpochRef.current++
  takesInputRef.current = takesInput
  if (!takesInput) pendingInputRef.current = null
  const holdSizeRef = useRef(pictureWhenShut && !syncSizeOnShow)
  holdSizeRef.current = pictureWhenShut && !syncSizeOnShow
  const pictureRef = useRef(pictureWhenShut)
  pictureRef.current = pictureWhenShut
  const claimHeldRef = useRef(claimHeld ?? takesInput)
  claimHeldRef.current = claimHeld ?? takesInput
  const claimStartedRef = useRef(false)
  return { takesInputRef, gateEpochRef, holdSizeRef, pictureRef, claimHeldRef, claimStartedRef }
}

/** On every change of the gate (shut, and opening again), nothing begun
 *  under the gate before outlives it: words being composed and the hidden
 *  field's text, wheel notches not sent yet, a drag the program is told
 *  about, input kept for a reconnect. A layout effect, so it is done before
 *  anything can be typed. */
export function useEmptyOnGateChange(
  takesInput: boolean,
  r: {
    composingRef: MutableRefObject<Composing>
    shadowInputRef: MutableRefObject<HTMLTextAreaElement | null>
    mouseWheelAccumRef: MutableRefObject<number>
    mouseWheelRafRef: MutableRefObject<number | null>
    sgrCancelRef: MutableRefObject<(() => void) | null>
    sgrDragRef: MutableRefObject<unknown>
    pendingInputRef: MutableRefObject<unknown>
    /** The session the pane shows: words being composed for another never reach it. */
    sessionId?: string
  },
): void {
  useLayoutEffect(() => {
    dropComposing(r.composingRef.current)
    // Only a new session; the ref is stable.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [r.sessionId])
  useLayoutEffect(() => {
    dropComposing(r.composingRef.current)
    if (r.shadowInputRef.current) r.shadowInputRef.current.value = ''
    r.mouseWheelAccumRef.current = 0
    if (r.mouseWheelRafRef.current !== null) {
      cancelAnimationFrame(r.mouseWheelRafRef.current)
      r.mouseWheelRafRef.current = null
    }
    r.sgrCancelRef.current?.()
    r.sgrDragRef.current = null
    r.pendingInputRef.current = null
    // Only the gate's changes; the refs are stable.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [takesInput])
}

/** Each choice of the person's (`choice` counts them; their click, Enter
 *  or row, never a reopening by itself): one claim with this pane's size,
 *  as a deliberate act would make, once the gate is open and the size no
 *  longer held. So "full size" is true every time, also after another
 *  viewer sized the session meanwhile. Without `choice`, the first letting
 *  go of a held size claims once. */
export function useClaimOnChoice(
  choice: number | undefined,
  takesInput: boolean,
  heldSize: boolean,
  claim: () => void,
  startedRef?: MutableRefObject<boolean>,
): void {
  const claimRef = useRef(claim)
  claimRef.current = claim
  const claimed = useRef(0)
  const wasHeld = useRef(heldSize)
  useEffect(() => {
    const letGo = wasHeld.current && !heldSize
    wasHeld.current = heldSize
    if (choice === undefined) {
      if (letGo) {
        if (startedRef) startedRef.current = true
        claimRef.current()
      }
      return
    }
    if (choice === claimed.current || !takesInput || heldSize) return
    claimed.current = choice
    if (startedRef) startedRef.current = true
    claimRef.current()
  }, [choice, takesInput, heldSize])
}

/** Does this pane want the session's size (the active claim)? A picture:
 *  exactly while the person's choice stands and it is on screen, whatever
 *  holds the cursor (a choice of the person's is the deliberate act; a
 *  picture never chosen never claims, not even to restore an old claim).
 *  Any other pane: its usual rule (`usual`). */
export function wantsClaim(r: Pick<InputGateRefs, 'pictureRef' | 'claimHeldRef' | 'claimStartedRef'>, visible: boolean, usual: () => boolean): boolean {
  return r.pictureRef.current ? r.claimHeldRef.current && r.claimStartedRef.current && visible : usual()
}

/** A picture pane lets its claim go when the person's choice ends (a new
 *  choice claims anew, once, when it is ready: useClaimOnChoice). Nothing
 *  is handed to another pane: after the window closes, the terminal behind
 *  gets its size back with the next deliberate act there (a click, a key). */
export function useClaimFollowsChoice(o: {
  picture: boolean
  claimHeld: boolean
  startedRef: MutableRefObject<boolean>
  recompute: () => void
}): void {
  const latest = useRef(o)
  latest.current = o
  useEffect(() => {
    if (!o.picture || o.claimHeld) return
    latest.current.startedRef.current = false
    latest.current.recompute()
  }, [o.picture, o.claimHeld])
}

/** How long a held picture waits for its first screen before it asks. */
export const PICTURE_EMPTY_ASK_MS = 1000

/** A held picture (`active`) that has nothing to draw about a second after
 *  it is ready asks once for a fresh screen (the grid's own resync: no
 *  size, no claim). Looking is all the person can do there, so it must
 *  never stay empty. */
export function useAskWhenEmpty(active: boolean, snapshotRef: MutableRefObject<unknown>, ask: () => void): void {
  const askRef = useRef(ask)
  askRef.current = ask
  useEffect(() => {
    if (!active) return
    const t = setTimeout(() => {
      if (snapshotRef.current == null) askRef.current()
    }, PICTURE_EMPTY_ASK_MS)
    return () => clearTimeout(t)
  }, [active, snapshotRef])
}

