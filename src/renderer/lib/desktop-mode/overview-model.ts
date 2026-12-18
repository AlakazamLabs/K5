// Desktop mode's Overview: every desktop (each workspace with the mode on) as
// a schematic thumbnail, pure. A thumbnail is the shared layout's windows as
// boxes with each one's kind and title; it is drawn, never a live picture.
//
// - Where a window sits: its slot when snapped, else its free rect. Minimised
//   windows and windows waiting in the background aren't on the desktop, so
//   they aren't in the thumbnail.
// - Order: the shared layout has no stacking (that is each client's own), so
//   windows are drawn in a fixed order: this client's stacking for the
//   workspace when it has one (bottom first), else by window id.

import type { ProjectWithWorkspaces } from '@/stores/projects'
import type { SerializedTab, Tab } from '@/stores/tabs-types'
import { desktopKindOfTab, type DesktopKind } from './dock-model'
import { desktopWindowOf } from './apply-ops'
import type { DesktopRect, DesktopSlot, DesktopState } from './types'

/** Where each slot sits, as fractions of the work area. */
export const SLOT_RECTS: Record<DesktopSlot, DesktopRect> = {
  l: [0, 0, 0.5, 1],
  r: [0.5, 0, 0.5, 1],
  tl: [0, 0, 0.5, 0.5],
  tr: [0.5, 0, 0.5, 0.5],
  bl: [0, 0.5, 0.5, 0.5],
  br: [0.5, 0.5, 0.5, 0.5],
  max: [0, 0, 1, 1],
}

export interface OverviewDesktop {
  projectId: string
  workspaceId: string
  /** `${projectId}:${workspaceId}`, the layout key. */
  layoutKey: string
  name: string
  /** The workspace's name when the project has more than one. */
  workspace: string | null
}

/** Every desktop, in the sidebar's order: each workspace of each project
 *  whose Desktop mode is on. */
export function overviewDesktops(projects: readonly ProjectWithWorkspaces[]): OverviewDesktop[] {
  const out: OverviewDesktop[] = []
  for (const p of projects) {
    if (p.desktopMode !== 1) continue
    const many = (p.workspaces?.length ?? 0) > 1
    for (const w of p.workspaces ?? []) {
      out.push({ projectId: p.id, workspaceId: w.id, layoutKey: `${p.id}:${w.id}`, name: p.name, workspace: many ? w.name || w.branch || null : null })
    }
  }
  return out
}

/** What a tab's window shows, from a live tab or a saved one. */
export interface OverviewTab {
  id: string
  title: string
  kind: DesktopKind
}

/** A saved tab's kind (its pane groups are a plain object, not a Map). */
export function overviewTabOfSaved(t: SerializedTab): OverviewTab {
  return { id: t.id, title: t.title, kind: desktopKindOfTab({ isSystemAgent: t.isSystemAgent ?? false, mosaicTree: t.mosaicTree, paneGroups: new Map(Object.entries(t.paneGroups ?? {})) } as unknown as Pick<Tab, 'isSystemAgent' | 'mosaicTree' | 'paneGroups'>) }
}

export function overviewTabOfLive(t: Pick<Tab, 'id' | 'title' | 'isSystemAgent' | 'mosaicTree' | 'paneGroups'>): OverviewTab {
  return { id: t.id, title: t.title, kind: desktopKindOfTab(t) }
}

const APP_KINDS: Record<string, DesktopKind> = { 'app:files': 'files', 'app:agent': 'agent', 'app:history': 'history', 'app:workspace': 'workspace' }

export interface OverviewWindow {
  id: string
  r: DesktopRect
  kind: DesktopKind
  title: string
}

/** The windows a thumbnail draws, bottom first. `order` is this client's
 *  stacking for the workspace (bottom first), if it has one. A window with
 *  no known tab (closed since) is left out. */
export function overviewWindows(state: DesktopState, tabs: readonly OverviewTab[], order: readonly string[] = []): OverviewWindow[] {
  const byId = new Map(tabs.map((t) => [t.id, t]))
  const rank = new Map(order.map((id, i) => [id, i]))
  const ids = Object.keys(state.windows).sort((a, b) => (rank.get(a) ?? -1) - (rank.get(b) ?? -1) || (a < b ? -1 : a > b ? 1 : 0))
  const out: OverviewWindow[] = []
  for (const id of ids) {
    const w = desktopWindowOf(state, id)
    if (!w || w.min) continue
    const app = APP_KINDS[id]
    const tab = byId.get(id)
    if (!app && !tab) continue
    out.push({ id, r: w.slot ? SLOT_RECTS[w.slot] : w.r, kind: app ?? tab!.kind, title: tab?.title ?? '' })
  }
  return out
}
