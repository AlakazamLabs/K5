// Desktop mode (0363, experimental): the shared layout's contract. Frozen in
// slice 1 so the windows lane and the chrome lane build against the same
// shapes; the daemon's store (`workspace_desktops.state_json`) holds exactly
// this, and the daemon applies the same ops with the same rules.
//
// Structure only. Positions, sizes, snaps, minimised and the dock pin are
// shared by every client of the workspace. Which window is on top and which
// one has focus are each client's own (`stores/desktop-stacking.ts`, a later
// slice) and are never stored here: there is no z and no raise.

/** Version of `DesktopState`. A reader that meets a newer one draws nothing
 *  rather than guess. */
export const DESKTOP_STATE_VERSION = 1

/** Where a snapped window sits: the left or right half, a corner quarter,
 *  or the whole work area. */
export type DesktopSlot = 'l' | 'r' | 'tl' | 'tr' | 'bl' | 'br' | 'max'

export const DESKTOP_SLOTS: readonly DesktopSlot[] = ['l', 'r', 'tl', 'tr', 'bl', 'br', 'max']

/** `[x, y, w, h]` as fractions (0..1) of the work area: the canvas minus
 *  the bottom bar's slim strip. Fractions, so screens of different sizes
 *  agree on the arrangement. */
export type DesktopRect = readonly [x: number, y: number, w: number, h: number]

export interface DesktopWindow {
  /** The free rect: where the window sits when it isn't snapped, and where
   *  it goes back to when a snap ends. */
  r: DesktopRect
  /** Snapped or filled; drawn from the slot, not from `r`. */
  slot?: DesktopSlot
  /** Minimised: not drawn; it lives inside its kind's dock app. */
  min?: true
}

export interface DesktopState {
  v: typeof DESKTOP_STATE_VERSION
  /** By window id: a tab id, or `app:<drawer>` for a drawer app. A tab with
   *  no entry here is "in the background" (an agent or the daemon opened
   *  it): it isn't drawn until the person opens it. */
  windows: Readonly<Record<string, DesktopWindow>>
  /** The dock stays shown (no auto-hide). Per workspace. */
  dockPinned: boolean
}

/** One change to the shared layout. The daemon applies a list of them in
 *  order; the client applies the same list optimistically. There is no
 *  raise: stacking is per client. */
export type DesktopOp =
  /** A window the person opened: its first rect (a cascade spot). */
  | { op: 'place'; id: string; r: DesktopRect }
  | { op: 'move'; id: string; r: DesktopRect }
  /** Snap into a slot, or `null` to go back to the free rect. */
  | { op: 'slot'; id: string; slot: DesktopSlot | null }
  | { op: 'min'; id: string; on: boolean }
  /** The window closed: drop its entry. */
  | { op: 'forget'; id: string }
  | { op: 'pin'; on: boolean }

/** The drawer apps' window ids (they replace the side drawers). */
export const DESKTOP_APP_IDS = ['app:files', 'app:agent', 'app:history', 'app:workspace'] as const
export type DesktopAppId = (typeof DESKTOP_APP_IDS)[number]

/** Limits, the same on the daemon (`/cli/workspace-layouts/desktop/op`). */
export const DESKTOP_LIMITS = {
  /** Window ids: non-empty, at most this many bytes, no control characters. */
  idBytes: 128,
  /** Ops in one request. */
  ops: 64,
  /** Windows in one workspace's state. */
  windows: 128,
  /** Smallest stored width or height, as a fraction of the work area. */
  minFraction: 0.05,
} as const

/** The smallest a window is drawn, in CSS px (the client clamps; the
 *  daemon only sees fractions). */
export const DESKTOP_MIN_WINDOW_PX = { w: 280, h: 160 } as const

export function emptyDesktopState(): DesktopState {
  return { v: DESKTOP_STATE_VERSION, windows: {}, dockPinned: false }
}
