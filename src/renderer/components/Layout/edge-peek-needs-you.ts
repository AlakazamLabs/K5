// Who needs you, for the hidden sidebar's edge (EdgePeek.tsx), by name: the
// rows whose needs-you ring the open sidebar would show, so the edge and the
// open sidebar's rings never disagree. In the Server view, the working
// agents (not retired ones), by the rail's fold (useNeedsYouRing); in Home,
// Home's own rows of the group shown, on any server, and its Grok Bots
// (components/Home/home-needs-you.ts). One string: the edge redraws only
// when it changes.

import { useProjectsStore } from '@/stores/projects'
import { useActivity, workspaceRollup } from '@/stores/activity'
import { primaryScope } from '@/kessel/server-scope'
import { rollupShowsNeedsYouRing } from '@/components/AgentStatus/useNeedsYouRing'
import { workingAgents, type RetiredInfo } from '@/lib/agent-retire'
import { usePageViewStore } from '@/stores/page-view'
import { useHomeNeedsYouNames } from '@/components/Home/home-needs-you'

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

/** The names, comma separated; empty when nobody needs you. In Home,
 *  Home's rows; elsewhere this server's agents. */
export function useNeedsYouNames(): string {
  const onHome = usePageViewStore((s) => s.page === 'home')
  const projects = useProjectsStore((s) => s.projects)
  const server = useActivity(primaryScope(), (s) =>
    needsYouNames(projects, (p) => rollupShowsNeedsYouRing(workspaceRollup(s, { projectId: p.id, path: p.path }))),
  )
  const home = useHomeNeedsYouNames(primaryScope())
  return onHome ? home : server
}

/** The edge's tip: who needs you, or nothing. */
export function needsYouTip(names: string): string | undefined {
  return names ? `Needs you: ${names}` : undefined
}
