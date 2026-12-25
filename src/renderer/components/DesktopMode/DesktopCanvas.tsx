// Desktop mode's canvas: the room drawn as a desktop. It attaches the
// workspace's shared layout (loaded from the daemon and kept live by its
// `desktop_changed` events) while it shows, and draws the room's tabs on it
// as windows (`DesktopWindows`: one keyed layer, so moving, raising or
// minimising a window never remounts it).
//
// The canvas is the work area: the bottom bar sits outside it, so no window
// can cover the bar's strip.

import { useEffect, useState } from 'react'
import { useRoom, useRoomProjects, useRoomTabs } from '@/components/Room/RoomContext'
import { attachDesktop, desktopKey } from '@/stores/desktop-mode'
import { DesktopWindows } from './DesktopWindows'
import { DesktopNarrowFrame } from './DesktopNarrowFrame'

/** `projectId:workspaceId` → its parts (a project id never holds a colon). */
export function splitLayoutKey(layoutKey: string): { projectId: string; workspaceId: string } | null {
  const i = layoutKey.indexOf(':')
  if (i <= 0 || i === layoutKey.length - 1) return null
  return { projectId: layoutKey.slice(0, i), workspaceId: layoutKey.slice(i + 1) }
}

/** `cwd` is the room's folder (the Files and Chats apps read it). */
export function DesktopCanvas({ cwd }: { cwd: string }): React.JSX.Element {
  const room = useRoom()
  const layoutKey = useRoomTabs((s) => s.activeWorkspaceKey)
  const parts = layoutKey ? splitLayoutKey(layoutKey) : null
  const projectPath = useRoomProjects((projects) => (parts ? projects.find((p) => p.id === parts.projectId)?.path ?? null : null))
  const key = layoutKey ? desktopKey(room.scope.id, layoutKey) : null
  const [shown, setShown] = useState(0)
  // No workspace, no window layer: nothing is drawn, whatever it last said.
  useEffect(() => {
    if (!key) setShown(0)
  }, [key])
  useEffect(() => {
    if (!parts || !projectPath) return
    return attachDesktop(room.scope, parts.projectId, parts.workspaceId, projectPath)
    // `parts` is derived from `layoutKey`.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [room.scope, layoutKey, projectPath])

  return (
    <div
      role="region"
      // Its own layer (isolate): what it holds (the windows, the toasts over
      // them) never paints over the bottom bar, its dock or its menus.
      className="relative isolate flex min-h-0 flex-1 items-center justify-center overflow-hidden"
      aria-label="Desktop"
      data-desktop-canvas=""
      data-desktop-key={key ?? undefined}
      data-toast-host="workspace"
    >
      {/* The window layer sits inside the frame: narrow, it shows the
          windows as tabs (DesktopNarrowFrame.tsx). */}
      <DesktopNarrowFrame>
        {key ? <DesktopWindows desktopKey={key} rootPath={cwd} onCount={setShown} /> : null}
        {shown === 0 ? (
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center">
            <p className="type-hint text-[var(--color-text-muted)] opacity-60" data-desktop-empty="">
              No windows open
            </p>
          </div>
        ) : null}
      </DesktopNarrowFrame>
    </div>
  )
}
