// Desktop mode: each workspace's shared desktop layout, as the client
// holds it. The daemon owns the truth (`workspace_desktops`, the
// `/cli/workspace-layouts/desktop/*` routes and the `desktop_changed`
// event); this store only draws it.
//
//   - Keyed by server and layout key (`${scope.id}|${projectId}:${workspaceId}`).
//   - `attachDesktop` (the canvas, while it shows) loads the layout and
//     listens on the workspace's socket for `desktop_changed` (and reloads
//     on every reconnect, for anything missed). It returns the detach.
//   - `apply(ops)` patches the copy right away (optimistic, with the same
//     rules the daemon uses, `lib/desktop-mode/apply-ops.ts`) and sends the
//     ops. The copy is the backend's last snapshot (the base) with every op
//     still in flight replayed on it. An answer, a load or a
//     `desktop_changed` becomes the base when its revision is newer (at the
//     same revision only while nothing is in flight); the ops in flight stay
//     on top. A failed op leaves at once (only its own change), then the
//     layout is loaded again. A host switch drops the ops in flight too.
//   - The backend is swappable (tests use the in-memory one).
//   - Stacking and focus are not here: they are each client's own.

import { create } from 'zustand'
import type { ServerScope } from '@/kessel/server-scope'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { subscribeToWorkspaceTabEvents } from '@/stores/session-events'
import { onActiveHostChange } from '@/stores/connect-host'
import { applyDesktopOps, isDesktopWindowId } from '@/lib/desktop-mode/apply-ops'
import { DESKTOP_SLOTS, DESKTOP_STATE_VERSION, emptyDesktopState, type DesktopOp, type DesktopState, type DesktopWindow } from '@/lib/desktop-mode/types'

export interface DesktopSnapshot {
  state: DesktopState
  revision: number
}

/** Which server and layout a key stands for (set by `attachDesktop`). */
export interface DesktopTarget {
  scope: ServerScope
  projectId: string
  workspaceId: string
}

/** Where the shared layout lives. */
export interface DesktopBackend {
  load(key: string, target: DesktopTarget | null): Promise<DesktopSnapshot>
  apply(key: string, target: DesktopTarget | null, ops: readonly DesktopOp[]): Promise<DesktopSnapshot>
}

/** A layout from the wire: a newer version than this client knows, or
 *  anything malformed, reads as empty (nothing drawn rather than a guess).
 *  A window whose rect isn't four finite numbers is left out; a slot this
 *  client doesn't know is dropped (the window stays, unsnapped). */
export function desktopStateFromWire(v: unknown): DesktopState {
  const s = v as Partial<DesktopState> | null
  if (!s || typeof s !== 'object' || s.v !== DESKTOP_STATE_VERSION || typeof s.windows !== 'object' || s.windows === null || Array.isArray(s.windows)) {
    return emptyDesktopState()
  }
  const windows: Record<string, DesktopWindow> = {}
  for (const [id, win] of Object.entries(s.windows as Record<string, unknown>)) {
    const r = (win as Partial<DesktopWindow> | null)?.r
    if (!isDesktopWindowId(id) || !Array.isArray(r) || r.length !== 4 || !r.every((n) => typeof n === 'number' && Number.isFinite(n))) continue
    // A slot this client doesn't know is left off: the window keeps its free rect.
    const { slot, ...rest } = win as DesktopWindow
    windows[id] = slot === undefined || DESKTOP_SLOTS.includes(slot) ? (win as DesktopWindow) : rest
  }
  return { v: DESKTOP_STATE_VERSION, windows, dockPinned: s.dockPinned === true }
}

function snapshotFromWire(v: unknown): DesktopSnapshot {
  const r = v as { state?: unknown; revision?: unknown } | null
  return { state: desktopStateFromWire(r?.state), revision: typeof r?.revision === 'number' ? r.revision : 0 }
}

/** The daemon's routes. */
export const daemonDesktopBackend: DesktopBackend = {
  load: async (_key, t) => {
    if (!t) throw new Error('desktop layout: no workspace attached')
    return snapshotFromWire(await daemonCliGet(t.scope, 'workspace-layouts/desktop/load', { project_id: t.projectId, workspace_id: t.workspaceId }))
  },
  apply: async (_key, t, ops) => {
    if (!t) throw new Error('desktop layout: no workspace attached')
    return snapshotFromWire(await daemonCliPost(t.scope, 'workspace-layouts/desktop/op', { projectId: t.projectId, workspaceId: t.workspaceId, ops }))
  },
}

/** This window's memory (tests). */
export function memoryDesktopBackend(): DesktopBackend {
  const rows = new Map<string, DesktopSnapshot>()
  const get = (key: string): DesktopSnapshot => rows.get(key) ?? { state: emptyDesktopState(), revision: 0 }
  return {
    load: async (key) => get(key),
    apply: async (key, _t, ops) => {
      const cur = get(key)
      const state = applyDesktopOps(cur.state, ops)
      const next = state === cur.state ? cur : { state, revision: cur.revision + 1 }
      rows.set(key, next)
      return next
    },
  }
}

let backend: DesktopBackend = daemonDesktopBackend
const targets = new Map<string, DesktopTarget>()
/** Scope ids that stand for the window's own server (its layouts go on a
 *  host switch). */
const windowScopeIds = new Set<string>()

/** Layouts read on `scope` stand for the window's own server when it is the
 *  primary one: they go on a host switch (`dropWindowServerDesktops`). */
export function noteWindowScope(scope: Pick<ServerScope, 'id' | 'isPrimary'>): void {
  if (scope.isPrimary) windowScopeIds.add(scope.id)
}

/** Swap the backend (tests). */
export function setDesktopBackend(next: DesktopBackend): void {
  backend = next
}

/** The store key for a server and a workspace layout key. */
export function desktopKey(scopeId: string, layoutKey: string): string {
  return `${scopeId}|${layoutKey}`
}

interface DesktopModeStore {
  desktops: Record<string, DesktopSnapshot>
  /** Fetch a workspace's layout. */
  load: (key: string) => Promise<void>
  /** Patch the copy now, then send the ops. */
  apply: (key: string, ops: readonly DesktopOp[]) => Promise<void>
  /** A snapshot from the backend or an event: kept only when newer. */
  receive: (key: string, snap: DesktopSnapshot) => void
}

const EMPTY: DesktopSnapshot = { state: emptyDesktopState(), revision: 0 }

/** Per key: the backend's last snapshot (`base`, null before any) and the
 *  ops sent and not answered yet, in order. The copy in `desktops` is the
 *  base with every pending op replayed, so an answer, an event or a failure
 *  changes only its own part. `view` is the copy this track last put there:
 *  when the store holds something else (it was cleared), the track is stale
 *  and starts again from what the store holds. */
interface Track {
  base: DesktopSnapshot | null
  pending: Array<{ id: number; ops: readonly DesktopOp[] }>
  view: DesktopSnapshot | undefined
}

const tracks = new Map<string, Track>()
let nextOpId = 1

/** Take `snap` as the base when it is at least as new. */
function takeBase(t: Track, snap: DesktopSnapshot): void {
  if (!t.base || snap.revision >= t.base.revision) t.base = snap
}

export const useDesktopModeStore = create<DesktopModeStore>((set, get) => {
  const trackOf = (key: string): Track => {
    const cur = get().desktops[key]
    const t = tracks.get(key)
    if (t && t.view === cur) return t
    const fresh: Track = { base: cur ?? null, pending: [], view: cur }
    tracks.set(key, fresh)
    return fresh
  }
  /** Still the key's track (not dropped by a host switch, not cleared). */
  const live = (key: string, t: Track): boolean => tracks.get(key) === t && get().desktops[key] === t.view
  /** Put the base plus the pending ops in `desktops`. */
  const show = (key: string, t: Track): void => {
    const base = t.base ?? EMPTY
    const state = t.pending.reduce((s, p) => applyDesktopOps(s, p.ops), base.state)
    const view = state === base.state ? base : { state, revision: base.revision }
    const cur = get().desktops[key]
    if (cur && cur.state === view.state && cur.revision === view.revision) {
      t.view = cur
      return
    }
    t.view = view
    set((s) => ({ desktops: { ...s.desktops, [key]: view } }))
  }
  return {
    desktops: {},
    load: async (key) => {
      const snap = await backend.load(key, targets.get(key) ?? null)
      get().receive(key, snap)
    },
    apply: async (key, ops) => {
      const t = trackOf(key)
      const id = nextOpId++
      t.pending.push({ id, ops })
      show(key, t)
      const settle = (): boolean => {
        const ok = live(key, t)
        t.pending = t.pending.filter((p) => p.id !== id)
        return ok
      }
      let snap: DesktopSnapshot
      try {
        snap = await backend.apply(key, targets.get(key) ?? null, ops)
      } catch (err) {
        // Not sent (an older server, a refusal, offline): only this op's
        // change goes, at once; the others still pending keep theirs. Then
        // the backend's copy, when it can be reached.
        if (settle()) {
          show(key, t)
          try {
            const loaded = await backend.load(key, targets.get(key) ?? null)
            if (live(key, t)) {
              takeBase(t, loaded)
              show(key, t)
            }
          } catch {
            /* unreachable: the base stays */
          }
        }
        throw err
      }
      // The answer already holds this op (or refused it at the same revision).
      if (settle()) {
        takeBase(t, snap)
        show(key, t)
      }
    },
    receive: (key, snap) => {
      const t = trackOf(key)
      if (t.base && snap.revision < t.base.revision) return
      if (t.base && snap.revision === t.base.revision && (t.pending.length > 0 || snap.state === t.base.state)) return
      t.base = snap
      show(key, t)
    },
  }
})

/** One workspace's layout (empty until loaded). */
export function useDesktopState(key: string | null): DesktopState {
  return useDesktopModeStore((s) => (key ? s.desktops[key]?.state : undefined) ?? EMPTY.state)
}

/** A socket that hasn't said hello by then (it can't connect yet) still
 *  gets the layout once. */
export const DESKTOP_ATTACH_LOAD_FALLBACK_MS = 2000

/** Load a workspace's layout and keep it live while the desktop shows:
 *  `desktop_changed` on the workspace's socket, and a load on every
 *  (re)connect, the first included (one load, after the socket listens, so
 *  nothing changes unseen in between). `projectPath` is the project's folder
 *  (the socket's filter). Returns the detach. */
export function attachDesktop(scope: ServerScope, projectId: string, workspaceId: string, projectPath: string): () => void {
  const key = desktopKey(scope.id, `${projectId}:${workspaceId}`)
  const target: DesktopTarget = { scope, projectId, workspaceId }
  targets.set(key, target)
  noteWindowScope(scope)
  const reload = (): void => void useDesktopModeStore.getState().load(key).catch(() => {})
  let fallback: ReturnType<typeof setTimeout> | null = setTimeout(() => {
    fallback = null
    reload()
  }, DESKTOP_ATTACH_LOAD_FALLBACK_MS)
  const unsubscribe = subscribeToWorkspaceTabEvents(scope, projectPath, {
    onHello: () => {
      if (fallback) clearTimeout(fallback)
      fallback = null
      reload()
    },
    onDesktopChanged: (ev) => {
      if (ev.project !== projectId || ev.workspace !== workspaceId) return
      useDesktopModeStore.getState().receive(key, { state: desktopStateFromWire(ev.state), revision: ev.revision })
    },
  })
  return () => {
    if (fallback) clearTimeout(fallback)
    unsubscribe()
    // Only this attach's own target: a remount (StrictMode, a quick switch)
    // may have set a newer one for the same key.
    if (targets.get(key) === target) targets.delete(key)
  }
}

/** The window's own server changed (a host switch): its layouts were that
 *  server's, keyed by the window's scope id, which doesn't change. Drop them
 *  so the new server's (maybe lower) revisions are taken, not ignored.
 *  Other servers' rooms keep theirs. */
export function dropWindowServerDesktops(): void {
  const gone = (k: string): boolean => windowScopeIds.has(k.slice(0, k.indexOf('|')))
  // Their ops in flight too: a late answer from the old server is not laid
  // over the new one's layout.
  for (const k of [...tracks.keys()]) if (gone(k)) tracks.delete(k)
  if (!Object.keys(useDesktopModeStore.getState().desktops).some(gone)) return
  useDesktopModeStore.setState((s) => ({ desktops: Object.fromEntries(Object.entries(s.desktops).filter(([k]) => !gone(k))) }))
}

onActiveHostChange(() => dropWindowServerDesktops())
