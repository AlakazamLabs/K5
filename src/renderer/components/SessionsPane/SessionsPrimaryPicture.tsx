// The Primary row's picture in the Sessions pane and tray: the workspace
// agent's own face, the same picture the Thread's header draws
// (`AgentAvatar`, from the room's server). Its address is the Primary's own,
// else the workspace's handle.

import { Suspense } from 'react'
import { useRoom, useRoomProjects } from '@/components/Room/RoomContext'
import { AgentAvatar } from '@/components/Thread/ThreadSenderAvatars'
import { workspaceHandle } from '@/lib/home-address'

export function SessionsPrimaryPicture({ address, cwd, size }: { address: string | null; cwd: string; size: number }): React.JSX.Element | null {
  const room = useRoom()
  const handle = useRoomProjects((projects) => {
    const p = projects.find((x) => x.path === cwd || x.workspaces?.some((w) => w.worktreePath === cwd))
    return p ? workspaceHandle(p) : null
  })
  const addr = address ?? handle
  if (!addr) return null
  return (
    <Suspense fallback={null}>
      <AgentAvatar addr={addr} label={addr} host={room.scope.isPrimary ? null : room.scope.hostKey} size={size} />
    </Suspense>
  )
}
