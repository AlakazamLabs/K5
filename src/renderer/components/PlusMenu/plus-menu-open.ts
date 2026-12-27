// The + panel that is open now, if any, so something outside it (a guided
// tour moving on) can close it. One panel is open at a time.

/** The panel's marker: tours and tests look for it. */
export const PLUS_MENU_SELECTOR = '[data-plus-menu]'

let closeOpen: (() => void) | null = null

/** The open panel registers its close here; the returned function lets go. */
export function notePlusMenuOpen(close: () => void): () => void {
  closeOpen = close
  return () => {
    if (closeOpen === close) closeOpen = null
  }
}

/** Close the + panel if one is open. */
export function closePlusMenu(): void {
  closeOpen?.()
}
