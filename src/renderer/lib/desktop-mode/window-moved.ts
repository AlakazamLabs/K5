// A page's dock moved without changing size: a Desktop window moved by its
// title bar, or a drawer pushed along by the sidebar (sidebar-moves-pages.ts).
// A browser page is a native view placed by its DOM box, and its
// ResizeObserver only hears size changes, so after a move the page is told to
// place itself again.

export const DESKTOP_WINDOW_MOVED = 'k2:desktop-window-moved'

export function announceDesktopWindowMoved(): void {
  window.dispatchEvent(new Event(DESKTOP_WINDOW_MOVED))
}
