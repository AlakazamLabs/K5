// The palette's Home agents: every agent row of every Home group, this
// server's and other servers' alike, listed before this server's other
// agents. The selected group comes first, then the others in their order,
// each row under its group's name ("In <group>"). A row in several groups
// is listed once, under the selected group if it is there, else the first
// group that has it. An agent of this server that is a Home row is listed
// only here, never again among this server's agents.
//
// Choosing one goes to Home, switches to its group and opens the row as
// Home's own row shortcuts do (`homeRowOpenableNow`, then `openHomeRow`).
// A row whose server is offline still opens, and Home shows its usual
// away state for it. A row that can't open at all (the agent gone from
// its server, no access there) is not opened: Home is left on its group.

import { useMemo } from 'react'
import { useHomesStore, type Home } from '@/stores/homes'
import { useProjectsStore } from '@/stores/projects'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { usePageViewStore } from '@/stores/page-view'
import { activeHomeHostKey, findWorkspaceForRow, parseHomeAddress } from '@/lib/home-address'
import { displayRows } from '@/lib/home-row-order'
import { openHomeRow } from '@/lib/home-open'
import { useHomeRowAvatar, useHomeRowColor } from '@/lib/home-avatars'
import { homeRowOpenableNow, rowPlace } from '@/components/Home/home-room'
import ProjectAvatar from '@/components/Sidebar/ProjectAvatar'

export interface HomeAgentResult {
  type: 'home-agent'
  /** The row's address (`handle::host`), its key. */
  address: string
  homeId: string
  homeName: string
  name: string
  /** The workspace on this server; null for a row on another server. */
  projectId: string | null
  path: string | null
  color: string | null
  iconUrl?: string | null
  /** The other server's name, as the row's machine chip says it; null on
   *  this server. */
  place: string | null
}

interface WorkspaceLike {
  id: string
  name: string
  path: string
  color: string
  handle?: string | null
  iconUrl?: string | null
}

/** Each space-separated word appears in the target, or else the query's
 *  letters appear in it in order ("kweb" finds "k2so-website"). */
export function fuzzyMatch(target: string, query: string): boolean {
  if (!query) return true
  const t = target.toLowerCase()
  const tokens = query.toLowerCase().split(/\s+/).filter(Boolean)
  if (tokens.every((tok) => t.includes(tok))) return true
  const chars = query.toLowerCase().replace(/\s+/g, '')
  let ti = 0
  for (let ci = 0; ci < chars.length; ci++) {
    const idx = t.indexOf(chars[ci], ti)
    if (idx === -1) return false
    ti = idx + 1
  }
  return true
}

/** The Home agents matching `query`, and the ids of this server's agents
 *  that are Home rows (matching or not), which the server list leaves out. */
export function buildHomeResults(input: {
  homes: readonly Home[]
  selectedId: string
  projects: readonly WorkspaceLike[]
  connectedKey: string
  hosts: ConnectHost[]
  query: string
}): { results: HomeAgentResult[]; homeProjectIds: ReadonlySet<string> } {
  const { homes, selectedId, projects, connectedKey, hosts, query } = input
  const ordered = [...homes.filter((h) => h.id === selectedId), ...homes.filter((h) => h.id !== selectedId)]
  const seen = new Set<string>()
  const homeProjectIds = new Set<string>()
  const results: HomeAgentResult[] = []
  for (const home of ordered) {
    for (const row of displayRows(home)) {
      // People and channels are not agents.
      if (row.kind || seen.has(row.address)) continue
      const parsed = parseHomeAddress(row.address)
      if (!parsed) continue
      seen.add(row.address)
      const ws = parsed.host === connectedKey ? findWorkspaceForRow([...projects], row) : null
      if (ws) homeProjectIds.add(ws.id)
      const place = rowPlace(parsed.host, connectedKey, hosts)
      const name = ws ? ws.name : row.label
      const found = ws
        ? fuzzyMatch(ws.name, query) || fuzzyMatch(ws.path, query)
        : fuzzyMatch(place ? `${name} ${place}` : name, query)
      if (!found) continue
      results.push({
        type: 'home-agent',
        address: row.address,
        homeId: home.id,
        homeName: home.name,
        name,
        projectId: ws?.id ?? null,
        path: ws?.path ?? null,
        color: ws?.color ?? null,
        iconUrl: ws?.iconUrl,
        place,
      })
    }
  }
  return { results, homeProjectIds }
}

/** `buildHomeResults` over the live stores. */
export function useHomeResults(query: string): { results: HomeAgentResult[]; homeProjectIds: ReadonlySet<string> } {
  const homes = useHomesStore((s) => s.homes)
  const selectedId = useHomesStore((s) => s.selectedId)
  const projects = useProjectsStore((s) => s.projects)
  const hosts = useConnectHostStore((s) => s.hosts)
  const connectedKey = useConnectHostStore((s) => activeHomeHostKey(s.activeHost))
  return useMemo(
    () => buildHomeResults({ homes, selectedId, projects, connectedKey, hosts, query: query.trim() }),
    [homes, selectedId, projects, connectedKey, hosts, query],
  )
}

/** Go to Home, on the row's group, and open the row there. */
export function openHomeAgent(result: Pick<HomeAgentResult, 'homeId' | 'address'>): void {
  const st = useHomesStore.getState()
  const row = st.homes.find((h) => h.id === result.homeId)?.rows.find((r) => r.address === result.address)
  if (!row) return
  if (st.selectedId !== result.homeId) st.selectHome(result.homeId)
  usePageViewStore.getState().setPage('home')
  if (homeRowOpenableNow(row)) openHomeRow(row)
}

/** A Home agent's picture: this server's agent as the server list draws
 *  it, another server's from this computer's cache (muted until its own
 *  colour is known, as on Home). */
export function HomeAgentAvatar({ result }: { result: HomeAgentResult }): React.JSX.Element {
  const cached = useHomeRowAvatar(result.address)
  const color = useHomeRowColor(result.address)
  if (result.projectId && result.path) {
    return (
      <ProjectAvatar
        projectPath={result.path}
        projectName={result.name}
        projectColor={result.color ?? 'var(--color-text-muted)'}
        projectId={result.projectId}
        iconUrl={result.iconUrl}
        size={24}
      />
    )
  }
  return (
    <ProjectAvatar
      projectPath={`home:${result.address}`}
      projectName={result.name}
      projectColor={color ?? 'var(--color-text-muted)'}
      iconUrl={cached}
      size={24}
      fetchIcon={false}
    />
  )
}
