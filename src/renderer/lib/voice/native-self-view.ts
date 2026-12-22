// The native self-view (0.46.17, macOS, behind videoRoomsPreview): your own
// camera in a small window of its own beside the call, drawn by the OS from
// the camera's own frames (Sew's `local:camera` native sink into an
// AVSampleBufferDisplayLayer; src-tauri/src/native_voice/self_view.rs)
// instead of this page's self-view tile (the webview sink, a VP8 encode, the
// bridge and a WebCodecs decode).
//
// The page says, from the window that shows the call, whether it wants the
// self-view: your camera is on or paused there (`voice_self_view {want,
// anchor}`, anchor: the call view's rect, for where the window sits). Rust
// answers every window with `self-view:state {available, showing, reason}`:
// while `showing`, the page's own self-view tile hides (the stage's grid
// leaves it out; a floating card that would show it shows your picture
// instead), and whenever it isn't (another OS, the sink refused, the window
// closed by the person, the camera paused) the page's tile is there as
// before. Never a blank tile.
//
// Instant self-view (0.47.8, Settings → Voice, the Mac app, on by default):
// `instant` goes with each want, and the window then shows the camera's own
// preview, drawn by macOS straight from the camera (Rust's
// native_voice/self_view_instant.rs). `release` with a want that ends because
// the camera went off or the call ended lets go of the preview layer Rust
// keeps for the camera's next sink.

import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { useEffect, useRef } from 'react'
import { create } from 'zustand'
import { isWebClient } from '@/lib/is-web'
import { peopleTiles } from './call-share'
import { videoLive } from './call-tile-picture'
import { LOCAL_CAMERA_TRACK, type LocalVideoState } from './video-engine'
import type { TileFrame } from './native-self-tile'
import { selfViewTimer } from './self-view-timing'
import type { CallPerson, VideoTile } from './video-labels'

/** Rust's event to every window. */
export const SELF_VIEW_EVENT = 'self-view:state'

/** A rect in this window, in CSS pixels from its top left. */
export interface SelfViewAnchor {
  x: number
  y: number
  width: number
  height: number
}

export interface NativeSelfViewState {
  /** This app draws the self-view natively (macOS). */
  available: boolean
  /** It is up now: the page's own self-view tile hides. */
  showing: boolean
  /** Why it isn't up while wanted: `closed`, `open_refused:<code>`,
   *  `no_pixel_buffer`, `window:<why>`. Null otherwise. */
  reason: string | null
  /** It is up in your own call tile (Instant self-view): the tile stays,
   *  opens no sink, and reports where its picture is (`useNativeSelfViewTile`). */
  tile: boolean
  /** The window whose tile it is up in (its label), while `tile`: only that
   *  window's page hands its tile over. */
  window: string | null
}

const NOT_SHOWING: NativeSelfViewState = { available: false, showing: false, reason: null, tile: false, window: null }

export const useNativeSelfView = create<NativeSelfViewState>(() => NOT_SHOWING)

/** The event's payload, or null when it isn't one. */
export function parseSelfViewState(v: unknown): NativeSelfViewState | null {
  if (!v || typeof v !== 'object' || Array.isArray(v)) return null
  const r = v as Record<string, unknown>
  if (typeof r.available !== 'boolean' || typeof r.showing !== 'boolean') return null
  if (r.reason !== null && r.reason !== undefined && typeof r.reason !== 'string') return null
  if (r.tile !== undefined && typeof r.tile !== 'boolean') return null
  if (r.window !== undefined && r.window !== null && typeof r.window !== 'string') return null
  return {
    available: r.available,
    showing: r.showing,
    reason: typeof r.reason === 'string' ? r.reason : null,
    tile: r.tile === true,
    window: typeof r.window === 'string' ? r.window : null,
  }
}

/** This window wants the self-view: the call shows here and your camera is
 *  on or paused (paused keeps the sink; the window hides until it runs). */
export function selfViewWanted(camera: LocalVideoState, callHere: boolean): boolean {
  return callHere && (camera === 'on' || camera === 'paused')
}

/** Your own camera's tile, which the native self-view draws instead. */
export function isOwnCameraTile(t: VideoTile): boolean {
  return t.self && t.source === 'camera' && t.key === LOCAL_CAMERA_TRACK
}

/** The stage's tiles while the native self-view shows: yours left out. With
 *  nobody else's video then, everyone as their picture (you included), as
 *  the stage draws a call with no video, so it is never empty. */
export function stageTilesForNativeSelf(tiles: readonly VideoTile[], people: readonly CallPerson[], showing: boolean): VideoTile[] {
  if (!showing || !tiles.some(isOwnCameraTile)) return [...tiles]
  const rest = tiles.filter((t) => !isOwnCameraTile(t))
  return videoLive(rest) ? rest : peopleTiles(rest, people)
}

/** The call view's rect in this window, for where the self-view sits: the
 *  stage's grid or its share, when one is on screen. */
export function callViewAnchor(doc: Document | null = typeof document === 'undefined' ? null : document): SelfViewAnchor | null {
  const el = doc?.querySelector('[data-testid="video-grid-box"], [data-testid="call-share-main"]')
  if (!el) return null
  const r = el.getBoundingClientRect()
  if (r.width <= 0 || r.height <= 0) return null
  return { x: r.left, y: r.top, width: r.width, height: r.height }
}

/** How a want is told: Instant self-view, and whether a want that ends
 *  ends because the camera went off or the call ended. */
export interface SelfViewHow {
  instant: boolean
  release: boolean
}

export interface SelfViewOps {
  /** Rust: this window wants it or not; answers whether it draws it. */
  tell(want: boolean, anchor: SelfViewAnchor | null, how: SelfViewHow): Promise<boolean>
  /** Rust: where your tile's picture is in this window (in-tile mode). */
  frame?(f: TileFrame): void
  /** Rust's state events; returns the unlisten. */
  listen(onState: (payload: unknown) => void): Promise<() => void>
}

function inApp(): boolean {
  return !isWebClient() && typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
}

const nativeOps: SelfViewOps = {
  tell: async (want, anchor, how) => {
    if (!inApp()) return false
    return (await invoke<unknown>('voice_self_view', { want, anchor, instant: how.instant, release: how.release })) === true
  },
  listen: async (onState) => {
    if (!inApp()) return () => {}
    return listen(SELF_VIEW_EVENT, (e) => onState(e.payload))
  },
  frame: (f) => {
    if (!inApp()) return
    invoke('voice_self_view_frame', { frame: f }).catch((err: unknown) => console.warn('[call] self-view frame not sent:', err))
  },
}

let ops: SelfViewOps = nativeOps
let listening: Promise<() => void> | null = null

function ensureListening(): void {
  if (listening) return
  // The timing switch (off by default): Rust times the native self-view too.
  selfViewTimer()
  listening = ops
    .listen((payload) => {
      const s = parseSelfViewState(payload)
      if (s) useNativeSelfView.setState(s)
    })
    .catch((err: unknown) => {
      console.warn('[call] self-view state not followed:', err)
      return () => {}
    })
}

/** While mounted in the window that shows the call: tell Rust whether this
 *  window wants the self-view (on each change, and no longer on unmount),
 *  and follow its state. `instant`: Settings → Voice → Instant self-view
 *  (a change while wanted is told again). `release` goes with the want that
 *  ends because your camera went off (`cameraOff`) or, on unmount, because
 *  the call ended here (`releaseOnUnmount`, or `cameraOff` then). A want
 *  that ends for another reason (the call moved to another window) owes
 *  that release until one of those comes, so a layer Rust keeps for the
 *  camera's next sink is let go exactly when nothing will reuse it. */
export function useNativeSelfViewWant(
  want: boolean,
  { instant = false, cameraOff = false, releaseOnUnmount = false }: { instant?: boolean; cameraOff?: boolean; releaseOnUnmount?: boolean } = {},
): void {
  const wanted = useRef(false)
  const owes = useRef(false)
  const latest = useRef({ instant, cameraOff, releaseOnUnmount })
  latest.current = { instant, cameraOff, releaseOnUnmount }
  const say = (w: boolean, how: SelfViewHow): void => {
    ops.tell(w, w ? callViewAnchor() : null, how).catch((err: unknown) => {
      // The page keeps its own tile: nothing else to do.
      console.warn('[call] native self-view not asked:', err)
    })
  }
  useEffect(() => {
    ensureListening()
  }, [])
  useEffect(() => {
    if (!want && !wanted.current) return
    wanted.current = want
    const release = !want && cameraOff
    owes.current = !want && !release
    say(want, { instant, release })
    // `cameraOff` is read with the want it ends; on its own, below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [want, instant])
  useEffect(() => {
    if (!cameraOff || !owes.current || wanted.current) return
    owes.current = false
    say(false, { instant: latest.current.instant, release: true })
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cameraOff])
  useEffect(
    () => () => {
      const now = latest.current
      const release = now.releaseOnUnmount || now.cameraOff
      if (wanted.current) {
        wanted.current = false
        ops.tell(false, null, { instant: now.instant, release }).catch(() => {})
      } else if (owes.current && release) {
        owes.current = false
        ops.tell(false, null, { instant: now.instant, release: true }).catch(() => {})
      }
    },
    [],
  )
}

/** Rust's rect op (in-tile mode), for `native-self-tile.ts`. */
export function sendTileFrame(f: TileFrame): void {
  ops.frame?.(f)
}

export function __setSelfViewOpsForTests(next: SelfViewOps | null): void {
  ops = next ?? nativeOps
  listening = null
  useNativeSelfView.setState(NOT_SHOWING)
}
