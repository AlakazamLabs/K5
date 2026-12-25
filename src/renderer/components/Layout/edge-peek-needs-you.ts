// Who needs you, for the hidden sidebar's edge (EdgePeek.tsx): the working
// agents (not retired ones) whose collapsed-rail icon would wear the
// needs-you ring, by name. The same fold as the rail's (useNeedsYouRing), so
// the edge and the open sidebar's rings never disagree. One string: the edge
// redraws only when it changes.

import { useProjectsStore } from '@/stores/projects'
import { useActivity, workspaceRollup } from '@/stores/activity'
import { primaryScope } from '@/kessel/server-scope'
import { rollupShowsNeedsYouRing } from '@/components/AgentStatus/useNeedsYouRing'
import { workingAgents, type RetiredInfo } from '@/lib/agent-retire'

interface NamedAgent {
  id: string
  path: string
  name: string
  retired?: RetiredInfo | null
}

/** The names of the working agents `ring` says need you, comma separated. */
export function needsYouNames<P extends NamedAgent>(projects: readonly P[], ring: (p: P) => boolean): string {
  return workingAgents(projects)
    .filter(ring)
    .map((p) => p.name)
    .join(', ')
}

/** The names, comma separated; empty when nobody needs you. */
export function useNeedsYouNames(): string {
  const projects = useProjectsStore((s) => s.projects)
  return useActivity(primaryScope(), (s) =>
    needsYouNames(projects, (p) => rollupShowsNeedsYouRing(workspaceRollup(s, { projectId: p.id, path: p.path }))),
  )
}

/** The edge's tip: who needs you, or nothing. */
export function needsYouTip(names: string): string | undefined {
  return names ? `Needs you: ${names}` : undefined
}
