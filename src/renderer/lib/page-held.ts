// Is the page held by something on top of it, so that a gesture meant for
// the page (the hidden sidebar's edge, its handle, the pictures rail) does
// nothing? Yes for what must be answered first: a modal dialog (one marked
// aria-modal="true"; the role only says what a dialog is, and an alert that
// covers nothing, a ringing call or a question in one pane, holds nothing),
// anything that dims or covers the page
// (`dialogOnTop`), the command palette, the running agents; or when the
// pointer is inside a dialog, popover or menu. A popover that stays open
// somewhere and covers nothing (a tour callout, the call popover, Usage,
// Keep awake, a note) doesn't hold it, and nor does one nobody can see
// (mounted in a tab or page kept but not shown, faded out, off screen).
//
// `isModalOpen` (workspace-switch-focus.ts) is the wider question (any
// dialog at all) and stays as it is for those that ask it.

import { useCommandPaletteStore } from '@/stores/command-palette'
import { useRunningAgentsStore } from '@/stores/running-agents'
import { dialogOnTop } from '@/lib/dialog-keys'
import { isEffectivelyHidden } from '@/lib/workspace-switch-focus'

/** Dialogs that hold the app until answered: modal means aria-modal="true". */
export const MODAL_SELECTOR = '[aria-modal="true"]'
/** What the pointer can be in that isn't the page: a dialog, a popover, a menu. */
export const OVERLAY_SELECTOR = '[role="dialog"], [role="alertdialog"], [aria-modal="true"], dialog, [role="menu"], [role="listbox"]'

/** Is the page held? `own`: the asker's own part, whose dialogs and menus
 *  don't count. `at`: the element under the pointer, when the question is
 *  about a pointer's gesture. */
export function pageHeld(own?: Element | null, at?: Element | null): boolean {
  if (useCommandPaletteStore.getState().isOpen || useRunningAgentsStore.getState().isOpen) return true
  if (typeof document === 'undefined') return false
  for (const m of document.querySelectorAll(MODAL_SELECTOR)) {
    if (!own?.contains(m) && seen(m)) return true
  }
  if (dialogOnTop()) return true
  const over = at?.closest(OVERLAY_SELECTOR) ?? null
  return over !== null && !own?.contains(over) && seen(over)
}

/** Can the person see it: drawn with a size, at least partly in the window,
 *  not inert, not hidden, and no faded-out (opacity 0) box around it. */
export function seen(el: Element): boolean {
  if (isEffectivelyHidden(el) || el.closest('[inert]')) return false
  const r = el.getBoundingClientRect()
  if (!(r.width > 0 && r.height > 0)) return false
  if (r.right <= 0 || r.bottom <= 0 || r.left >= window.innerWidth || r.top >= window.innerHeight) return false
  for (let n: Element | null = el; n; n = n.parentElement) {
    if (window.getComputedStyle(n).opacity === '0') return false
  }
  return true
}

/** The element under a pointer, if the engine can say. */
export function elementAt(x: number, y: number): Element | null {
  return typeof document !== 'undefined' && typeof document.elementFromPoint === 'function' ? document.elementFromPoint(x, y) : null
}
