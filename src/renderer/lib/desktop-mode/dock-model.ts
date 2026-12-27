// Desktop mode: what the dock shows, pure. One app per kind of window, in a
// fixed order; each app lists its windows (the room's tabs, then the drawer
// apps), how many are open, how many are minimised and how many wait "in
// the background" (a tab with no entry in the shared layout: an agent or the
// daemon opened it, and it isn't drawn until the person opens it).
//
// Frozen in slice 1 so the bottom bar (chrome lane) and the windows (windows
// lane) read the same model.

import type { FileViewerItemData, Tab } from '@/stores/tabs-types'
import { DOC_KINDS, docKindOfFile } from '@/lib/doc-kinds'
import { DESKTOP_APP_IDS, type DesktopAppId, type DesktopState } from './types'
import { desktopWindowOf } from './apply-ops'

export type DesktopKind =
  | 'chat'
  | 'terminal'
  | 'browser'
  /** A file of one of the kinds in lib/doc-kinds, by the kind's id. */
  | `doc:${string}`
  /** Any other file. */
  | 'file'
  | 'changes'
  | 'design'
  | 'mobile'
  | 'remote-desktop'
  | 'files'
  | 'agent'
  | 'history'
  | 'workspace'

/** Dock order: the room's kinds (the file types in the + menu's order), then
 *  the drawer apps. */
export const DESKTOP_KIND_ORDER: readonly DesktopKind[] = [
  'chat',
  'terminal',
  'browser',
  ...DOC_KINDS.map((k) => `doc:${k.id}` as const),
  'file',
  'changes',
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
 *  shows; a file by its name, so one renamed to another type moves there. */
export function desktopKindOfTab(tab: Pick<Tab, 'isSystemAgent' | 'mosaicTree' | 'paneGroups'>): DesktopKind {
  if (tab.isSystemAgent) return 'chat'
  const first = tab.paneGroups.values().next().value
  const item = first?.items[first.activeItemIndex] ?? first?.items[0]
  switch (item?.type) {
    case 'agent':
      return 'chat'
    case 'browser':
      return 'browser'
    case 'file-viewer': {
      const kind = docKindOfFile((item.data as Partial<FileViewerItemData>).filePath ?? '')
      return kind ? `doc:${kind.id}` : 'file'
    }
    case 'changes':
      return 'changes'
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

/** Every tab of a room, in every column: the main strip, then each split
 *  column in order (a tab is listed once). The desktop shows them all as
 *  windows, whichever column holds them. */
export function allDesktopTabs<T extends Pick<Tab, 'id'>>(tabs: readonly T[], extraGroups: ReadonlyArray<{ tabs: readonly T[] }> = []): T[] {
  const seen = new Set<string>()
  const out: T[] = []
  for (const t of [tabs, ...extraGroups.map((g) => g.tabs)].flat()) {
    if (seen.has(t.id)) continue
    seen.add(t.id)
    out.push(t)
  }
  return out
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
 *  `DESKTOP_KIND_ORDER`. Drawer apps show only once they have an entry.
 *  Pass `allDesktopTabs(s.tabs, s.extraGroups)`, never the main strip
 *  alone. */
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
    const entry = desktopWindowOf(state, tab.id)
    add(desktopKindOfTab(tab), { id: tab.id, title: tab.title, placed: !!entry, minimised: entry?.min === true })
  }
  for (const id of DESKTOP_APP_IDS) {
    const entry = desktopWindowOf(state, id)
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

/** The App Bar's two sides: the pinned apps in the order they were pinned,
 *  with or without a window; then every other app that has one. */
export interface AppBar {
  pinned: DockApp[]
  temporary: DockApp[]
}

export function appBarModel(apps: readonly DockApp[], pins: readonly DesktopKind[]): AppBar {
  const byKind = new Map(apps.map((a) => [a.kind, a]))
  return {
    pinned: pins.map((kind) => byKind.get(kind) ?? { kind, windows: [], open: 0, minimised: 0, background: 0 }),
    temporary: apps.filter((a) => !pins.includes(a.kind)),
  }
}
