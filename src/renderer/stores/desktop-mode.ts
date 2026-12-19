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
//     ops. The answer, or a `desktop_changed`, replaces the copy when its
//     revision is newer. While any op is in flight, a snapshot at the copy's
//     revision (a load, an event) is not taken: it would undo the optimistic
//     change. A failed send loads the layout again, which takes back only
//     its own change (a later op in flight keeps its own).
//   - The backend is swappable (tests use the in-memory one).
//   - Stacking and focus are not here: they are each client's own.

import { create } from 'zustand'
import type { ServerScope } from '@/kessel/server-scope'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { subscribeToWorkspaceTabEvents } from '@/stores/session-events'
import { onActiveHostChange } from '@/stores/connect-host'
import { applyDesktopOps, isDesktopWindowId } from '@/lib/desktop-mode/apply-ops'
import { DESKTOP_STATE_VERSION, emptyDesktopState, type DesktopOp, type DesktopState, type DesktopWindow } from '@/lib/desktop-mode/types'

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
 *  A window whose rect isn't four finite numbers is left out. */
export function desktopStateFromWire(v: unknown): DesktopState {
  const s = v as Partial<DesktopState> | null
  if (!s || typeof s !== 'object' || s.v !== DESKTOP_STATE_VERSION || typeof s.windows !== 'object' || s.windows === null || Array.isArray(s.windows)) {
    return emptyDesktopState()
  }
  const windows: Record<string, DesktopWindow> = {}
  for (const [id, win] of Object.entries(s.windows as Record<string, unknown>)) {
    const r = (win as Partial<DesktopWindow> | null)?.r
    if (isDesktopWindowId(id) && Array.isArray(r) && r.length === 4 && r.every((n) => typeof n === 'number' && Number.isFinite(n))) windows[id] = win as DesktopWindow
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

/** Ops sent and not answered yet, per key. */
const inFlight = new Map<string, number>()

function settle(key: string): void {
  const n = (inFlight.get(key) ?? 0) - 1
  if (n > 0) inFlight.set(key, n)
  else inFlight.delete(key)
}

export const useDesktopModeStore = create<DesktopModeStore>((set, get) => ({
  desktops: {},
  load: async (key) => {
    const snap = await backend.load(key, targets.get(key) ?? null)
    get().receive(key, snap)
  },
  apply: async (key, ops) => {
    const cur = get().desktops[key] ?? EMPTY
    const state = applyDesktopOps(cur.state, ops)
    if (state !== cur.state) set((s) => ({ desktops: { ...s.desktops, [key]: { state, revision: cur.revision } } }))
    inFlight.set(key, (inFlight.get(key) ?? 0) + 1)
    let snap: DesktopSnapshot
    try {
      snap = await backend.apply(key, targets.get(key) ?? null, ops)
    } catch (err) {
      // Not sent (an older server, a refusal, offline): the backend's copy
      // takes this change back. Unreachable too, and nothing else in
      // flight: the copy from before this op, unless something newer came.
      settle(key)
      try {
        await get().load(key)
      } catch {
        const now = get().desktops[key]
        if (!inFlight.has(key) && now && now.revision === cur.revision) set((s) => ({ desktops: { ...s.desktops, [key]: cur } }))
      }
      throw err
    }
    settle(key)
    get().receive(key, snap)
  },
  receive: (key, snap) => {
    const cur = get().desktops[key]
    if (cur && snap.revision < cur.revision) return
    if (cur && snap.revision === cur.revision && inFlight.has(key)) return
    if (cur && snap.revision === cur.revision && snap.state === cur.state) return
    set((s) => ({ desktops: { ...s.desktops, [key]: snap } }))
  },
}))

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
  if (scope.isPrimary) windowScopeIds.add(scope.id)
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
  if (!Object.keys(useDesktopModeStore.getState().desktops).some(gone)) return
  useDesktopModeStore.setState((s) => ({ desktops: Object.fromEntries(Object.entries(s.desktops).filter(([k]) => !gone(k))) }))
}

onActiveHostChange(() => dropWindowServerDesktops())
