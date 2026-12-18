// Desktop mode: a window was moved without changing size. A browser page is a
// native view placed by its DOM box, and its ResizeObserver only hears size
// changes, so after a move the page is told to place itself again.

export const DESKTOP_WINDOW_MOVED = 'k2:desktop-window-moved'

export function announceDesktopWindowMoved(): void {
  window.dispatchEvent(new Event(DESKTOP_WINDOW_MOVED))
}
