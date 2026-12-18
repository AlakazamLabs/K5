// Desktop mode: what the dock shows, pure. One app per kind of window, in a
// fixed order; each app lists its windows (the room's tabs, then the drawer
// apps), how many are open, how many are minimised and how many wait "in
// the background" (a tab with no entry in the shared layout: an agent or the
// daemon opened it, and it isn't drawn until the person opens it).
//
// Frozen in slice 1 so the bottom bar (chrome lane) and the windows (windows
// lane) read the same model.

import type { Tab } from '@/stores/tabs-types'
import { DESKTOP_APP_IDS, type DesktopAppId, type DesktopState } from './types'

export type DesktopKind =
  | 'chat'
  | 'terminal'
  | 'browser'
  | 'file'
  | 'design'
  | 'mobile'
  | 'remote-desktop'
  | 'files'
  | 'agent'
  | 'history'
  | 'workspace'

/** Dock order: the room's kinds, then the drawer apps. */
export const DESKTOP_KIND_ORDER: readonly DesktopKind[] = [
  'chat',
  'terminal',
  'browser',
  'file',
  'design',
  'mobile',
  'remote-desktop',
  'files',
  'agent',
  'history',
  'workspace',
]

const APP_KIND: Record<DesktopAppId, DesktopKind> = {
  'app:files': 'files',
  'app:agent': 'agent',
  'app:history': 'history',
  'app:workspace': 'workspace',
}

/** The kind of a tab's window: the Chat tab, else what its first pane
 *  shows. */
export function desktopKindOfTab(tab: Pick<Tab, 'isSystemAgent' | 'mosaicTree' | 'paneGroups'>): DesktopKind {
  if (tab.isSystemAgent) return 'chat'
  const first = tab.paneGroups.values().next().value
  const item = first?.items[first.activeItemIndex] ?? first?.items[0]
  switch (item?.type) {
    case 'agent':
      return 'chat'
    case 'browser':
      return 'browser'
    case 'file-viewer':
    case 'changes':
      return 'file'
    case 'design':
      return 'design'
    case 'mobile':
      return 'mobile'
    case 'desktop':
      return 'remote-desktop'
    default:
      return 'terminal'
  }
}

export interface DockWindow {
  id: string
  title: string
  /** Has an entry in the shared layout (drawn, or minimised). */
  placed: boolean
  minimised: boolean
}

export interface DockApp {
  kind: DesktopKind
  windows: DockWindow[]
  /** Windows on the desktop (placed and not minimised). */
  open: number
  minimised: number
  /** Tabs with no entry yet: waiting in the background. */
  background: number
}

/** The dock for one workspace: every kind that has a window, in
 *  `DESKTOP_KIND_ORDER`. Drawer apps show only once they have an entry. */
export function dockModel(
  tabs: readonly Pick<Tab, 'id' | 'title' | 'isSystemAgent' | 'mosaicTree' | 'paneGroups'>[],
  state: DesktopState,
): DockApp[] {
  const byKind = new Map<DesktopKind, DockWindow[]>()
  const add = (kind: DesktopKind, w: DockWindow): void => {
    const list = byKind.get(kind)
    if (list) list.push(w)
    else byKind.set(kind, [w])
  }
  for (const tab of tabs) {
    const entry = state.windows[tab.id]
    add(desktopKindOfTab(tab), { id: tab.id, title: tab.title, placed: !!entry, minimised: entry?.min === true })
  }
  for (const id of DESKTOP_APP_IDS) {
    const entry = state.windows[id]
    if (entry) add(APP_KIND[id], { id, title: '', placed: true, minimised: entry.min === true })
  }
  const out: DockApp[] = []
  for (const kind of DESKTOP_KIND_ORDER) {
    const windows = byKind.get(kind)
    if (!windows) continue
    out.push({
      kind,
      windows,
      open: windows.filter((w) => w.placed && !w.minimised).length,
      minimised: windows.filter((w) => w.minimised).length,
      background: windows.filter((w) => !w.placed).length,
    })
  }
  return out
}
