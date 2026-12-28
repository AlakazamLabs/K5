// When a terminal may take the cursor by itself (on ready, on a reconnect,
// on the app coming back): never from a field or a control the person is in,
// never while a dialog it isn't inside holds the app.

import { isEffectivelyHidden } from '@/lib/workspace-switch-focus'
import { dialogOnTop, inDialogOnTop } from '@/lib/dialog-keys'
import { useCommandPaletteStore } from '@/stores/command-palette'
import { useRunningAgentsStore } from '@/stores/running-agents'
import { MODAL_SELECTOR } from '@/lib/page-held'
/** Anything the cursor can be in that isn't the page: a dialog, a popover, a menu. */
const OVERLAY_SELECTOR = '[role="dialog"], [role="alertdialog"], [aria-modal="true"], dialog, [role="menu"], [role="listbox"]'

/** Does a terminal stand down from taking the cursor by itself? Yes when a
 *  modal dialog is on screen that it isn't inside (one marked modal, a
 *  dimmed one, the command palette, the running agents), or the cursor is in
 *  a dialog, popover or menu it isn't inside. A non-modal popover that stays
 *  open somewhere (a tour callout, a status popover) doesn't stop it. */
export function terminalStandsDown(el: HTMLElement): boolean {
  if (useCommandPaletteStore.getState().isOpen || useRunningAgentsStore.getState().isOpen) return true
  for (const m of document.querySelectorAll(MODAL_SELECTOR)) {
    if (!m.contains(el) && !isEffectivelyHidden(m)) return true
  }
  if (dialogOnTop() && !inDialogOnTop(el)) return true
  const a = document.activeElement
  const holder = a && a !== document.body ? a.closest(OVERLAY_SELECTOR) : null
  return holder !== null && !holder.contains(el)
}

/**
 * Focus the terminal shadow input only when safe — never steal from the
 * agent compose bar, Settings fields, or other interactive UI.
 *
 * 0.40.87 regression: `forceGridResync` flipped phase ready→connecting→ready
 * (grid-stall-no-frame after 20s idle), re-running the shadow keyboard
 * effect which always called `el.focus()` and yanked keystrokes out of the
 * compose textarea mid-type.
 */
export function focusTerminalShadowIfSafe(
  el: HTMLElement | null | undefined,
  container?: HTMLElement | null,
): void {
  if (!el) return
  // In the "Needs you" window the cursor rests beside the terminal until its gate
  // puts it in (`useGate`): one that attaches late leaves it there. Drawn anew
  // while it had the cursor, it takes it back.
  if (el.closest('[data-ny-agent]') && document.activeElement?.matches('[data-ny-agent], [data-dialog-box]')) return
  // A key meant for a dialog must never reach a terminal behind it: it takes
  // nothing then (`terminalStandsDown`). Inside the dialog it does; after it
  // closes, all do again.
  if (terminalStandsDown(el)) return
  const active = document.activeElement as HTMLElement | null
  if (active && active !== document.body && active !== el && !active.closest('[aria-hidden="true"]')) { // not one in a tab just hidden: terminal-focus-safe.test.ts
    if (container && (active === container || container.contains(active))) {
      // Focus already inside this pane (shadow/container) — ok to re-pin.
    } else if (
      active.tagName === 'INPUT' ||
      active.tagName === 'TEXTAREA' ||
      active.tagName === 'SELECT' ||
      active.isContentEditable ||
      active.closest(
        'input, textarea, select, button, [contenteditable="true"], [role="textbox"]',
      )
    ) {
      return
    }
  }
  el.focus({ preventScroll: true })
}
