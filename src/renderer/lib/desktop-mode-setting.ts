// "Desktop mode" (0363, experimental): per workspace, for everyone on the
// server. On, the workspace's tabs and drawers become windows on a desktop,
// with one bottom bar in place of the top bar; off (the default) is today's
// tabs, byte for byte. Daemon-owned (`projects.desktop_mode`, 0/1) and
// written through `POST /cli/workspace/set` by the owner or an Admin (the
// daemon's Admin floor; agents can't set it). The daemon's
// `projects_changed` brings every client of the room along. The writer has
// the shape of `writeSessionsInThread`.

import { emit } from '@tauri-apps/api/event'
import { daemonCliPost } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'
import type { PatchProjects } from '@/components/Settings/pinned-tab-settings'

export const DESKTOP_MODE_FIELD = 'desktop_mode'

/** The Settings row (and its search entry) for the switch. */
export const DESKTOP_MODE_SETTINGS_ID = 'projects.desktop-mode'

/** A daemon Project row's `desktopMode` (0/1), or the room index's boolean.
 *  Missing (an older daemon) → off. */
export function isDesktopModeOn(project: { desktopMode?: number | boolean | null } | null | undefined): boolean {
  const v = project?.desktopMode
  if (v === undefined || v === null) return false
  return typeof v === 'boolean' ? v : v === 1
}

/** Write the switch on the workspace's server, then mirror it into the
 *  given projects list right away (the daemon's `projects_changed` refetch
 *  brings every other client along). */
export async function writeDesktopMode(
  scope: ServerScope,
  project: { id: string; path: string },
  on: boolean,
  patchProjects: PatchProjects | null,
): Promise<void> {
  await daemonCliPost(scope, 'workspace/set', {
    project: project.path,
    fields: { [DESKTOP_MODE_FIELD]: on ? '1' : '0' },
  })
  patchProjects?.((projects) => projects.map((p) => (p.id === project.id ? { ...p, desktopMode: on ? 1 : 0 } : p)))
  // This computer's other windows (`sync:projects` is this daemon's bus).
  if (scope.isPrimary || !scope.isRemote) void emit('sync:projects').catch(() => {})
}
