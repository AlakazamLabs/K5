// The needs-you ring for a place that says who needs you but draws no status
// cluster (the hidden sidebar's edge line). The same fold (`agentStatus`)
// over the same daemon rollup as `useAgentStatus`, and the same
// `showsNeedsYouRing` decides it, so it never disagrees with a row's
// triangle. Needs you outranks every other status, so this client's "not
// viewed", live and the tooltips can't change it and aren't read.
//
// The selector runs on every activity update, for every agent. The
// store keeps a workspace's rollup object while it says the same, so the
// answer is kept per rollup object: an update that leaves this workspace
// alone costs the store's own lookup (as every status hook's) and one
// cache hit: no clock read, no status view built.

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
