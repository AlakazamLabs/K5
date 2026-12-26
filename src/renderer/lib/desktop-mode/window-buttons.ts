// Desktop mode on macOS, the sidebar collapsed and Hidden: the window's own
// buttons go with it. They hide (the native hidden flag a Garden's
// `stoplights = "hidden"` uses) while the sidebar is away, and come back in
// the corner above it as it starts to slide in, until it has slid out.
// `windowButtonsHidden` is the whole rule; the facts it reads are set here by
// the parts that know them, per window (module state per webview), and every
// change re-applies the buttons (stores/style.ts). Each fact is a count, so
// two parts flipping in one commit never leave a stale answer, and every fact
// is false at start: a window that loads, reloads or restarts shows its
// buttons until its desktop says otherwise.
//
// Never hidden: in full screen or while moving into or out of it (the green
// button is the way out; lib/mac-fullscreen.ts says which, never the
// window's size); with the sidebar open or as pictures; outside Desktop mode
// or with it parked (Settings, another page, Overview); on Linux, Windows or
// the web. Zen's own setting wins whatever this says.

export interface WindowButtonFacts {
  /** macOS: the window's own native buttons. */
  mac: boolean
  /** A desktop's buttons strip is drawn and on screen (not parked under
   *  Settings, Zen, another page or Overview). */
  desktop: boolean
  /** The sidebar is collapsed and Hidden (it peeks from the edge). */
  sidebarAway: boolean
  /** The sidebar is slid in (drawn: sliding in, open, held, sliding out). */
  peekShown: boolean
  /** In macOS full screen, or moving into or out of it. */
  fullscreen: boolean
  /** Zen holds the buttons (this window shows Zen): its own "hidden" or not.
   *  Null while the Style holds them. */
  zenHidden: boolean | null
}

/** Are the window's own buttons hidden? */
export function windowButtonsHidden(f: WindowButtonFacts): boolean {
  if (!f.mac) return false
  if (f.zenHidden !== null) return f.zenHidden
  return f.desktop && f.sidebarAway && !f.peekShown && !f.fullscreen
}

let desktop = 0
let sidebarAway = 0
let peekShown = 0
const listeners = new Set<() => void>()

function counted(get: () => number, set: (n: number) => void, on: boolean): void {
  const before = get() > 0
  set(Math.max(0, get() + (on ? 1 : -1)))
  if (get() > 0 !== before) for (const fn of [...listeners]) fn()
}

/** The desktop's buttons strip is drawn and on screen (DesktopWindowButtons). */
export function setButtonsDesktop(on: boolean): void {
  counted(() => desktop, (n) => (desktop = n), on)
}

/** The desktop's sidebar is collapsed and Hidden (DesktopWindowButtons). */
export function setButtonsSidebarAway(on: boolean): void {
  counted(() => sidebarAway, (n) => (sidebarAway = n), on)
}

/** The Hidden sidebar is drawn (EdgePeek). */
export function setButtonsPeekShown(on: boolean): void {
  counted(() => peekShown, (n) => (peekShown = n), on)
}

/** This window's facts, as the parts above set them. */
export function windowButtonFacts(): Pick<WindowButtonFacts, 'desktop' | 'sidebarAway' | 'peekShown'> {
  return { desktop: desktop > 0, sidebarAway: sidebarAway > 0, peekShown: peekShown > 0 }
}

/** Called when a fact changes (the Style re-applies the buttons). */
export function onWindowButtonFacts(fn: () => void): () => void {
  listeners.add(fn)
  return () => {
    listeners.delete(fn)
  }
}

/** Tests: every fact back to its start. */
export function __resetWindowButtonsForTests(): void {
  desktop = 0
  sidebarAway = 0
  peekShown = 0
}

/** The native buttons' rectangle, window px: they don't zoom; the cluster
 *  (9px in, three 14px buttons 9px apart) ends 69px past the window's inset,
 *  in the strip as tall as the top bar (its bottom, window px, as drawn). */
export const WINDOW_BUTTONS_RIGHT_PX = 69
/** How near (window px) the pointer may be to count as on the buttons. */
export const WINDOW_BUTTONS_NEAR_PX = 8

export function windowButtonsRect(inset: number, stripBottom: number): { left: number; top: number; right: number; bottom: number } {
  return { left: 0, top: 0, right: WINDOW_BUTTONS_RIGHT_PX + Math.max(0, inset), bottom: Math.max(0, stripBottom) }
}

/** Is the pointer's last known place on the buttons, or bordering them? */
export function nearWindowButtons(p: { x: number; y: number }, rect: { left: number; top: number; right: number; bottom: number }, near = WINDOW_BUTTONS_NEAR_PX): boolean {
  return p.x >= rect.left - near && p.x <= rect.right + near && p.y >= rect.top - near && p.y <= rect.bottom + near
}
