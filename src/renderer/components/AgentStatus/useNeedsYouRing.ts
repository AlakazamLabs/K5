// The needs-you ring for a place that draws the ring but not the status
// cluster: the collapsed rail's icon. The same fold (`agentStatus`) over the
// same daemon rollup as `useAgentStatus`, so the icon and its row's triangle
// never disagree, and the same `showsNeedsYouRing` decides it. Needs you
// outranks every other status, so this client's "not viewed", live and the
// tooltips can't change it and aren't read. One plain boolean: the icon
// redraws only when the ring turns on or off.
//
// The selector runs on every activity update, for every rail icon. The
// store keeps a workspace's rollup object while it says the same, so the
// answer is kept per rollup object: an update that leaves this workspace
// alone costs the store's own lookup (as every status hook's) and one
// cache hit: no clock read, no status view built.

import type { ServerScope } from '@/kessel/server-scope'
import { useActivity, workspaceRollup } from '@/stores/activity'
import { agentStatus, showsNeedsYouRing, type AgentRollupInput } from '@/lib/agent-status'

const answers = new WeakMap<AgentRollupInput, boolean>()

/** The ring for one rollup (null: no rows, no ring), worked out once per
 *  rollup object. `now: 0`: the fold reads the clock only for tooltips,
 *  which the ring never shows. */
export function rollupShowsNeedsYouRing(rollup: AgentRollupInput | null): boolean {
  if (!rollup) return false
  let ring = answers.get(rollup)
  if (ring === undefined) {
    ring = showsNeedsYouRing(agentStatus({ rollup, unseen: null, heartbeatEnabled: false, now: 0 }))
    answers.set(rollup, ring)
  }
  return ring
}

export function useNeedsYouRing(
  scope: Pick<ServerScope, 'id'>,
  ref: { projectId?: string | null; path?: string | null },
): boolean {
  // Made once per render, not once per update.
  const at = { projectId: ref.projectId ?? null, path: ref.path ?? null }
  const ring = useActivity(scope, (s) => rollupShowsNeedsYouRing(workspaceRollup(s, at)))
  return ring === true
}
