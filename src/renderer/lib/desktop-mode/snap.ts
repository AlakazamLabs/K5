// Desktop mode: snapping, pure. A window dragged to the work area's edge
// shows where it would snap and takes that slot on release; the keys do the
// same for the focused window.
//
//   - Left or right edge: that half. A corner: that quarter. The top edge:
//     the whole desktop. Measured from the work area, so the bottom bar's
//     strip (outside it) is never a target and stays clear.
//   - Keys (rebindable): ⌃⌘← / ⌃⌘→ the left or right half, ⌃⌘↑ fill, ⌃⌘↓
//     back to the free size (or minimise when already free). Off macOS the
//     same with Ctrl+Alt+Shift (Ctrl+Alt+arrows are Home's and some systems').

import { effectiveKeybinding, keyEventMatchesCombo, type KeyComboEventLike } from '@shared/hotkeys'
import type { DesktopSlot } from './types'

/** How close to an edge the pointer must be, in px. */
export const SNAP_EDGE_PX = 8
/** How close to a corner (along both edges), in px. */
export const SNAP_CORNER_PX = 24

/** The slot a pointer at (`x`,`y`) in a `w`×`h` work area would snap to. */
export function snapZoneAt(x: number, y: number, w: number, h: number): DesktopSlot | null {
  const nearL = x <= SNAP_CORNER_PX
  const nearR = x >= w - SNAP_CORNER_PX
  const nearT = y <= SNAP_CORNER_PX
  const nearB = y >= h - SNAP_CORNER_PX
  if (nearT && nearL) return 'tl'
  if (nearT && nearR) return 'tr'
  if (nearB && nearL) return 'bl'
  if (nearB && nearR) return 'br'
  if (x <= SNAP_EDGE_PX) return 'l'
  if (x >= w - SNAP_EDGE_PX) return 'r'
  if (y <= SNAP_EDGE_PX) return 'max'
  return null
}

/** The HOTKEYS ids for the snap keys. */
export const DESKTOP_SNAP_KEY_IDS = {
  left: 'desktopSnapLeft',
  right: 'desktopSnapRight',
  fill: 'desktopFill',
  restore: 'desktopRestore',
} as const

export type DesktopKeyAction = 'l' | 'r' | 'max' | 'restore'

/** What a keydown asks of the focused window (the effective bindings). */
export function desktopKeyAction(e: KeyComboEventLike, keybindings: Record<string, string> | null | undefined, isMac: boolean): DesktopKeyAction | null {
  const is = (id: string): boolean => keyEventMatchesCombo(e, effectiveKeybinding(keybindings, id, isMac))
  if (is(DESKTOP_SNAP_KEY_IDS.left)) return 'l'
  if (is(DESKTOP_SNAP_KEY_IDS.right)) return 'r'
  if (is(DESKTOP_SNAP_KEY_IDS.fill)) return 'max'
  if (is(DESKTOP_SNAP_KEY_IDS.restore)) return 'restore'
  return null
}

/** The slot a key gives a window now in `current`: pressing the slot it is
 *  in already puts it back to its free size. */
export function slotForKey(action: Exclude<DesktopKeyAction, 'restore'>, current: DesktopSlot | undefined): DesktopSlot | null {
  return current === action ? null : action
}

/** Does the focused element keep these keys? Anything inside a dialog. */
export function desktopKeysKeptBy(target: EventTarget | null): boolean {
  if (!target || typeof (target as Element).closest !== 'function') return false
  return (target as Element).closest('[role="dialog"], [role="alertdialog"]') !== null
}
