// Desktop mode: each workspace's shared desktop layout, as the client
// holds it. The daemon owns the truth (slice 2: `workspace_desktops`, the
// `/cli/workspace-layouts/desktop/*` routes and the `desktop_changed`
// event); this store only draws it.
//
//   - Keyed by server and layout key (`${scope.id}|${projectId}:${workspaceId}`).
//   - `apply(ops)` patches the copy right away (optimistic, with the same
//     rules the daemon uses, `lib/desktop-mode/apply-ops.ts`) and sends the
//     ops through the backend. The backend's answer (and later every
//     `desktop_changed`) replaces the copy when its revision is newer.
//   - The backend is swappable. Until the daemon's store lands it is in
//     memory (this window only), which is enough for the empty desktop and
//     for building the windows against.
//   - Stacking and focus are not here: they are each client's own.

import { create } from 'zustand'
import { applyDesktopOps } from '@/lib/desktop-mode/apply-ops'
import { emptyDesktopState, type DesktopOp, type DesktopState } from '@/lib/desktop-mode/types'

export interface DesktopSnapshot {
  state: DesktopState
  revision: number
}

/** Where the shared layout lives. Slice 2 swaps in the daemon's. */
export interface DesktopBackend {
  load(key: string): Promise<DesktopSnapshot>
  apply(key: string, ops: readonly DesktopOp[]): Promise<DesktopSnapshot>
}

/** This window's memory: the backend until the daemon's store lands. */
export function memoryDesktopBackend(): DesktopBackend {
  const rows = new Map<string, DesktopSnapshot>()
  const get = (key: string): DesktopSnapshot => rows.get(key) ?? { state: emptyDesktopState(), revision: 0 }
  return {
    load: async (key) => get(key),
    apply: async (key, ops) => {
      const cur = get(key)
      const state = applyDesktopOps(cur.state, ops)
      const next = state === cur.state ? cur : { state, revision: cur.revision + 1 }
      rows.set(key, next)
      return next
    },
  }
}

let backend: DesktopBackend = memoryDesktopBackend()

/** Swap the backend (slice 2: the daemon's; tests: a fake). */
export function setDesktopBackend(next: DesktopBackend): void {
  backend = next
}

/** The store key for a server and a workspace layout key. */
export function desktopKey(scopeId: string, layoutKey: string): string {
  return `${scopeId}|${layoutKey}`
}

interface DesktopModeStore {
  desktops: Record<string, DesktopSnapshot>
  /** Fetch a workspace's layout (on room show). */
  load: (key: string) => Promise<void>
  /** Patch the copy now, then send the ops. */
  apply: (key: string, ops: readonly DesktopOp[]) => Promise<void>
  /** A newer snapshot from the backend or an event: kept only when newer. */
  receive: (key: string, snap: DesktopSnapshot) => void
}

const EMPTY: DesktopSnapshot = { state: emptyDesktopState(), revision: 0 }

export const useDesktopModeStore = create<DesktopModeStore>((set, get) => ({
  desktops: {},
  load: async (key) => {
    const snap = await backend.load(key)
    get().receive(key, snap)
  },
  apply: async (key, ops) => {
    const cur = get().desktops[key] ?? EMPTY
    const state = applyDesktopOps(cur.state, ops)
    if (state !== cur.state) set((s) => ({ desktops: { ...s.desktops, [key]: { state, revision: cur.revision } } }))
    const snap = await backend.apply(key, ops)
    get().receive(key, snap)
  },
  receive: (key, snap) => {
    const cur = get().desktops[key]
    if (cur && snap.revision < cur.revision) return
    if (cur && snap.revision === cur.revision && snap.state === cur.state) return
    set((s) => ({ desktops: { ...s.desktops, [key]: snap } }))
  },
}))

/** One workspace's layout (empty until loaded). */
export function useDesktopState(key: string | null): DesktopState {
  return useDesktopModeStore((s) => (key ? s.desktops[key]?.state : undefined) ?? EMPTY.state)
}
