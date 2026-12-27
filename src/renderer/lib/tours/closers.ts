// Surfaces a tour step can close when the tour moves on (`TourStep.close`).
// Only ones with a store: Help, the Usage and Keep awake menus and the
// profile panel keep their open state inside their components, so their
// steps wait for the person to close them instead.

import { useContextMenuStore } from '@/stores/context-menu'
import { useServerSwitcherStore } from '@/stores/server-switcher'
import { closePlusMenu } from '@/components/PlusMenu/plus-menu-open'

/** The shared ContextMenu (the view menu). */
export function closeTourContextMenu(): void {
  const s = useContextMenuStore.getState()
  if (s.isOpen) s.close()
}

/** The tab bar's + panel. */
export function closeTourPlusMenu(): void {
  closePlusMenu()
}

/** The server switcher's list. */
export function closeTourServerSwitcher(): void {
  if (useServerSwitcherStore.getState().open) useServerSwitcherStore.getState().setOpen(false)
}
