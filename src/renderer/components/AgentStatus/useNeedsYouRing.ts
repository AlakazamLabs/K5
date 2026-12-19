// The needs-you ring for a place that draws the ring but not the status
// cluster: the collapsed rail's icon. The same fold (`agentStatus`) over the
// same daemon rollup as `useAgentStatus`, so the icon and its row's triangle
// never disagree, and the same `showsNeedsYouRing` decides it. Needs you
// outranks every other status, so this client's "not viewed", live and the
// tooltips can't change it and aren't read. One plain boolean: the icon
// redraws only when the ring turns on or off.

import type { ServerScope } from '@/kessel/server-scope'
import { useActivity, workspaceRollup } from '@/stores/activity'
import { agentStatus, showsNeedsYouRing } from '@/lib/agent-status'

export function useNeedsYouRing(
  scope: Pick<ServerScope, 'id'>,
  ref: { projectId?: string | null; path?: string | null },
): boolean {
  const projectId = ref.projectId ?? null
  const path = ref.path ?? null
  const ring = useActivity(scope, (s) =>
    showsNeedsYouRing(agentStatus({ rollup: workspaceRollup(s, { projectId, path }), unseen: null, heartbeatEnabled: false })),
  )
  return ring === true
}
