// Desktop mode's canvas: the room drawn as a desktop. Slice 1 draws the
// empty desktop and loads the workspace's shared layout; the windows lane
// draws the tabs and drawer apps on it as windows (one keyed layer, so
// moving, raising or minimising a window never remounts it).
//
// The canvas is the work area: the bottom bar sits outside it, so no window
// can cover the bar's strip.

import { useEffect } from 'react'
import { useRoom, useRoomTabs } from '@/components/Room/RoomContext'
import { desktopKey, useDesktopModeStore } from '@/stores/desktop-mode'

/** `cwd` is the room's folder (the windows lane opens tabs with it). */
export function DesktopCanvas(_props: { cwd: string }): React.JSX.Element {
  const room = useRoom()
  const layoutKey = useRoomTabs((s) => s.activeWorkspaceKey)
  const key = layoutKey ? desktopKey(room.scope.id, layoutKey) : null
  const load = useDesktopModeStore((s) => s.load)
  useEffect(() => {
    if (key) void load(key).catch(() => {})
  }, [key, load])

  return (
    <div
      role="region"
      className="relative flex min-h-0 flex-1 items-center justify-center overflow-hidden"
      aria-label="Desktop"
      data-desktop-canvas=""
      data-desktop-key={key ?? undefined}
      data-toast-host="workspace"
    >
      <p className="type-hint text-[var(--color-text-muted)] opacity-60" data-desktop-empty="">
        No windows open
      </p>
    </div>
  )
}
