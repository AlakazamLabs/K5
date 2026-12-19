// Desktop mode: the window's own room and its desktop's store key, for the
// bottom bar (it sits outside the room's provider, as the top bar does).

import { useStore } from 'zustand'
import { primaryRoom, type Room } from '@/stores/room'
import { desktopKey } from '@/stores/desktop-mode'

export function useWindowDesktop(): { room: Room; key: string | null } {
  const room = primaryRoom()
  const layoutKey = useStore(room.tabs, (s) => s.activeWorkspaceKey)
  return { room, key: layoutKey ? desktopKey(room.scope.id, layoutKey) : null }
}
