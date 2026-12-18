// The bottom bar's dock, bound to the window's own room (the bar sits outside
// the room's provider, as the top bar does): this workspace's shared layout,
// the pin and when the dock shows. A floating (unpinned) dock that shows
// claims its box over a Browser page.

import { useCallback, useRef } from 'react'
import { useStore } from 'zustand'
import { primaryRoom } from '@/stores/room'
import { desktopKey, useDesktopModeStore, useDesktopState } from '@/stores/desktop-mode'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { DesktopDock } from './DesktopDock'
import { useDockShown } from './useDockShown'

export function DesktopDockHost(): React.JSX.Element | null {
  const room = primaryRoom()
  const layoutKey = useStore(room.tabs, (s) => s.activeWorkspaceKey)
  const key = layoutKey ? desktopKey(room.scope.id, layoutKey) : null
  const state = useDesktopState(key)
  const pinned = state.dockPinned
  const dockRef = useRef<HTMLElement | null>(null)
  const dock = useDockShown({ pinned, enabled: key !== null, dockRef })
  useBrowserOverlay({ active: dock.shown && !pinned, ref: dockRef, kind: 'popover' })

  const { keepShown } = dock
  const onPin = useCallback(
    (on: boolean) => {
      if (!key) return
      // Let go under the pointer: it stays up until the pointer leaves.
      if (!on) keepShown()
      void useDesktopModeStore.getState().apply(key, [{ op: 'pin', on }]).catch(() => {})
    },
    [key, keepShown],
  )

  if (!key) return null
  return (
    <div data-desktop-dock-slot="" onBlur={dock.onBlur}>
      <DesktopDock
        room={room}
        storeKey={key}
        state={state}
        shown={dock.shown}
        motion={dock.motion}
        dockRef={dockRef}
        onPin={onPin}
        onMenu={dock.onMenu}
        onEscape={dock.onEscape}
      />
    </div>
  )
}
