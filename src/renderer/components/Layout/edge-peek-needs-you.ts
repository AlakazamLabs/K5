// Who needs you, for the hidden sidebar's edge (EdgePeek.tsx), by name: the
// rows whose needs-you ring the open sidebar would show, so the edge and the
// open sidebar's rings never disagree. In the Server view, the working
// agents (not retired ones), by the rows' own fold (useNeedsYouRing) and the
// cards waiting on you; in Home,
// Home's own rows of the group shown, on any server, and its Grok Bots
// (components/Home/home-needs-you.ts). One string: the edge redraws only
// when it changes.
//
// And, for the slim rail of pictures (joined-agents.ts), which of some agents
// of this server need you, by id.

import { useMemo } from 'react'
import { useProjectsStore } from '@/stores/projects'
import { useActivity, workspaceRollup } from '@/stores/activity'
import { primaryScope } from '@/kessel/server-scope'
import { rollupShowsNeedsYouRing } from '@/components/AgentStatus/useNeedsYouRing'
import { workingAgents, type RetiredInfo } from '@/lib/agent-retire'
import { usePageViewStore } from '@/stores/page-view'
import { threadSumForProject, useUnreadStore } from '@/stores/unread'
import { useHomeNeedsYouNames } from '@/components/Home/home-needs-you'
import { useConnectHostStore } from '@/stores/connect-host'
import { connectedLoginHeld } from '@/lib/connected-login'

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
  const ids = useIdsNeedingYou(projects)
  const server = useMemo(() => {
    const needs = new Set(ids.split('\n'))
    return needsYouNames(projects, (p) => needs.has(p.id))
  }, [projects, ids])
  const home = useHomeNeedsYouNames(primaryScope())
  return onHome ? home : server
}

/** Which of these agents of this server need you now, by a wait or by cards
 *  waiting on you: their ids, one a line, with empty lines between. */
export function useIdsNeedingYou(agents: readonly { id: string; path: string }[]): string {
  const waits = useActivity(primaryScope(), (s) =>
    agents.filter((p) => rollupShowsNeedsYouRing(workspaceRollup(s, { projectId: p.id, path: p.path }))).map((p) => p.id).join('\n'),
  )
  const cards = useUnreadStore((s) => agents.filter((p) => (threadSumForProject(s, p.id)?.waiting ?? 0) > 0).map((p) => p.id).join('\n'))
  // An ended session's activity and cards were the old login's: nobody.
  const held = useConnectHostStore(connectedLoginHeld)
  return held ? `${waits}\n${cards}` : ''
}

/** The edge's tip: who needs you, or nothing. */
export function needsYouTip(names: string): string | undefined {
  return names ? `Needs you: ${names}` : undefined
}
