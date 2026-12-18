// Desktop mode: when the dock shows. Pure rules plus a small timer machine,
// so the hook (`components/DesktopMode/useDockShown.ts`) only wires events.
//
// - The bottom bar's strip (the top bar's items) always shows. The dock sits
//   in the middle of the bar and rises above the strip while it shows.
// - Pinned (saved per workspace, in the shared layout): always shown.
// - Otherwise it hides, and comes back when the pointer rests within
//   `DOCK_EDGE_PX` of the bar's bottom edge for `DOCK_REVEAL_MS`, with no
//   button held. One timer, cleared when the pointer leaves the edge, so a
//   window dragged past the edge never brings it up.
// - Once shown it stays while the pointer is on the dock or at the edge, or
//   while a dock menu is open; `DOCK_HIDE_MS` after the pointer leaves, it
//   hides again.
// - The keyboard chord (`toggleDesktopDock`) shows or hides it by hand.

import { effectiveKeybinding, keyEventMatchesCombo, type KeyComboEventLike } from '@shared/hotkeys'

/** How close to the bar's bottom edge the pointer brings the dock (CSS px). */
export const DOCK_EDGE_PX = 8
/** How long the pointer rests at the edge before the dock comes up. */
export const DOCK_REVEAL_MS = 250
/** How long after the pointer leaves the dock it goes away. */
export const DOCK_HIDE_MS = 400

/** The registry id of the dock's chord (`@shared/hotkeys`, rebindable). */
export const DOCK_TOGGLE_HOTKEY = 'toggleDesktopDock'

export interface DockPointer {
  x: number
  y: number
  /** `MouseEvent.buttons`: anything held (a window being dragged) never
   *  brings the dock up. */
  buttons: number
}

/** The bar's box, in the same space as the pointer's client coordinates. */
export interface DockEdgeBox {
  left: number
  right: number
  bottom: number
}

/** The pointer is at the bar's bottom edge, across the bar's width, with no
 *  button held. Below the bar (the window's own inset) counts too. */
export function atDockEdge(p: DockPointer, box: DockEdgeBox): boolean {
  return p.buttons === 0 && p.x >= box.left && p.x <= box.right && p.y >= box.bottom - DOCK_EDGE_PX
}

/** Slide in Glass; none under reduce motion (and none in Terminal, by CSS). */
export function dockMotion(reducedMotion: boolean): 'slide' | 'none' {
  return reducedMotion ? 'none' : 'slide'
}

/** The dock's chord, as this person has it bound: ⌃⌘B on macOS, Ctrl+Alt+B
 *  elsewhere. AltGr (Windows reports Ctrl+Alt) types a character, so it
 *  never counts. */
export function isDockToggleChord(e: KeyComboEventLike, keybindings: Record<string, string> | null | undefined, isMac: boolean): boolean {
  if (!isMac && e.ctrlKey && e.altKey && typeof e.getModifierState === 'function' && e.getModifierState('AltGraph')) return false
  return keyEventMatchesCombo(e, effectiveKeybinding(keybindings, DOCK_TOGGLE_HOTKEY, isMac))
}

interface Timers {
  set: (fn: () => void, ms: number) => unknown
  clear: (id: unknown) => void
}

const REAL_TIMERS: Timers = {
  set: (fn, ms) => setTimeout(fn, ms),
  clear: (id) => clearTimeout(id as ReturnType<typeof setTimeout>),
}

/** The pointer's half of auto-hide: shown by resting at the edge, hidden a
 *  moment after leaving. Pinned and the keyboard are the hook's. */
export class DockAutoHide {
  private shown = false
  private revealTimer: unknown = null
  private hideTimer: unknown = null

  constructor(
    private readonly onChange: (shown: boolean) => void,
    private readonly timers: Timers = REAL_TIMERS,
  ) {}

  get isShown(): boolean {
    return this.shown
  }

  /** Every pointer move. `atEdge`: `atDockEdge`. `keep`: on the dock, or a
   *  dock menu is open, so it doesn't go. */
  pointer(atEdge: boolean, keep: boolean): void {
    if (this.shown) {
      if (atEdge || keep) this.clearHide()
      else if (this.hideTimer === null) this.hideTimer = this.timers.set(() => {
        this.hideTimer = null
        this.set(false)
      }, DOCK_HIDE_MS)
      return
    }
    if (!atEdge) return this.clearReveal()
    if (this.revealTimer === null) this.revealTimer = this.timers.set(() => {
      this.revealTimer = null
      this.set(true)
    }, DOCK_REVEAL_MS)
  }

  /** The pointer left the window. */
  leave(keep: boolean): void {
    this.clearReveal()
    if (this.shown && !keep) this.pointer(false, false)
  }

  /** Show or hide now (unpinning under the pointer keeps it up). */
  force(shown: boolean): void {
    this.clearReveal()
    this.clearHide()
    this.set(shown)
  }

  dispose(): void {
    this.clearReveal()
    this.clearHide()
  }

  private set(shown: boolean): void {
    if (this.shown === shown) return
    this.shown = shown
    this.onChange(shown)
  }

  private clearReveal(): void {
    if (this.revealTimer !== null) this.timers.clear(this.revealTimer)
    this.revealTimer = null
  }

  private clearHide(): void {
    if (this.hideTimer !== null) this.timers.clear(this.hideTimer)
    this.hideTimer = null
  }
}
