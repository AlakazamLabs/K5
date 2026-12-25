// What the Chat tab's Sessions dock is showing, per server and workspace, so
// the session headers (Primary's lives outside the tab tree, in the pinned
// chat's retainer) can draw the Sessions button when the pane isn't floating,
// and the button can open the dock's tray. Window state only.

import { create } from 'zustand'
import { primaryLabel } from '@/lib/primary-label'
import { isOnScreen } from '@/lib/off-window-chat'

export interface DockEntry {
  /** The pane floats, or the header's Sessions button stands in for it. */
  mode: 'pane' | 'icon'
  count: number
  needsYou: number
  trayOpen: boolean
}

interface DockState {
  byKey: Record<string, DockEntry>
  /** The window's own Chat tab shows this sidecar (its name), for the title
   *  bar; null while it shows Primary or anything else. */
  windowShown: string | null
}

export const useSessionsDockStore = create<DockState>(() => ({ byKey: {}, windowShown: null }))

/** What the title bar names while the window's Chat tab shows the Sessions
 *  dock: the sidecar shown, else the workspace agent's own name (the Thread
 *  header's), else "Primary" while no name is known. */
export function windowTitleSession(shownName: string | null, primaryName: string | null = null): string {
  return shownName ?? primaryLabel(primaryName)
}

/** The window's Chat tab shows `name` (null: no Sessions dock there). */
export function setWindowShownSession(name: string | null): void {
  if (useSessionsDockStore.getState().windowShown !== name) useSessionsDockStore.setState({ windowShown: name })
}

export function dockKey(scopeId: string, projectId: string): string {
  return `${scopeId}|${projectId}`
}

/** Publish (or, with null, withdraw) the dock's state. Keeps the tray's
 *  open flag; a pane closes it. */
export function setDockEntry(key: string, next: Omit<DockEntry, 'trayOpen'> | null): void {
  useSessionsDockStore.setState((s) => {
    const cur = s.byKey[key]
    if (!next) {
      if (!cur) return s
      const { [key]: _gone, ...rest } = s.byKey
      return { byKey: rest }
    }
    const trayOpen = next.mode === 'icon' && (cur?.trayOpen ?? false)
    if (cur && cur.mode === next.mode && cur.count === next.count && cur.needsYou === next.needsYou && cur.trayOpen === trayOpen) return s
    return { byKey: { ...s.byKey, [key]: { ...next, trayOpen } } }
  })
}

export function setTrayOpen(key: string, open: boolean): void {
  useSessionsDockStore.setState((s) => {
    const cur = s.byKey[key]
    if (!cur || cur.trayOpen === open) return s
    return { byKey: { ...s.byKey, [key]: { ...cur, trayOpen: open } } }
  })
}

// The button each header draws, so the tray drops from the one on screen.
const anchors = new Map<string, Set<HTMLElement>>()

export function registerDockAnchor(key: string, el: HTMLElement): () => void {
  let set = anchors.get(key)
  if (!set) anchors.set(key, (set = new Set()))
  set.add(el)
  return () => {
    set.delete(el)
    if (set.size === 0) anchors.delete(key)
  }
}

/** The button on screen. A hidden header's measures 0 wide; the main session's, while a sidecar is shown, is in its
 *  kept chat parked out of the window, laid out but 20,000 px to the left. */
export function dockAnchor(key: string): HTMLElement | null {
  for (const el of anchors.get(key) ?? []) if (isOnScreen(el)) return el
  return null
}
