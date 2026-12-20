// Desktop mode: is the desktop really on screen for the person? Every key,
// pointer rule and nudge the mode adds acts only then; otherwise the key goes
// on as if Desktop mode weren't here.
//
// Parked: Settings, Zen or a page that isn't the room covers it (the room
// stays mounted under them, hidden or inert). Also not on screen for keys:
// under a hidden or inert wrapper, with a dialog open, or while Settings →
// Key Bindings records a chord.

import { useSettingsStore } from '@/stores/settings'
import { isRoomPage, usePageViewStore } from '@/stores/page-view'
import { isModalOpen } from '@/lib/workspace-switch-focus'
import { useZenShown, zenShownNow } from '@/lib/zen/zen-view'

/** Settings → Key Bindings marks the button that is recording keys. */
const RECORDING_KEYS = '[data-keybinding-capture]'

/** Settings, Zen or another page covers the room. */
export function desktopParked(): boolean {
  return !!useSettingsStore.getState().settingsOpen || !isRoomPage(usePageViewStore.getState().page) || zenShownNow()
}

/** The desktop that holds `el` is on screen and free for its keys. `except`:
 *  a dialog of the mode's own that doesn't count (Overview's sheet). */
export function desktopOnScreen(el: Element | null, except?: Element | null): boolean {
  if (!el || el.closest('[aria-hidden="true"], [inert]')) return false
  if (desktopParked()) return false
  if (typeof document !== 'undefined' && document.querySelector(RECORDING_KEYS)) return false
  return !isModalOpen(except)
}

/** A key the mode may take: on screen, and not mid-composition (an IME). */
export function desktopKeyFree(e: KeyboardEvent, el: Element | null, except?: Element | null): boolean {
  return !e.isComposing && desktopOnScreen(el, except)
}

/** React: not parked (Settings, Zen or another page over the room). */
export function useDesktopOnScreen(): boolean {
  const page = usePageViewStore((s) => s.page)
  const settingsOpen = useSettingsStore((s) => s.settingsOpen)
  const zen = useZenShown()
  return isRoomPage(page) && !settingsOpen && !zen
}
