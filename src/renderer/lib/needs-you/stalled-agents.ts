// The agents that need you: a terminal of theirs waits for a person and
// nothing else in it goes on. The top bar's triangle, its number and the
// "Needs you" window read this list, and nothing else.
//
// One truth: `stalledByRollup`, the rollup's ring (`rollupShowsNeedsYouRing`)
// as on every agent's row. Never a card, never an unread count. When the
// server says "stalled" on its own, only that function changes.
//
// Nothing at all while the window's own login has ended. The window's
// server: every working agent, from its live activity. Each server of Home:
// what Home's own checks bring into the pool (the app's one loop asks them,
// home-room.ts' ServerStatusPoll): its last summary, read with a usable
// login that may open agents there, while it is at most about three asks
// old at the pace in force; then its rows leave by themselves, also when
// nothing else changes. Its agents with a Home row by the row's name,
// picture and group; one without, by that server's own list
// (stalled-names.ts). Each server once, never the window's own under a
// second key. Not on the web page (it reaches only its own server).

import { useEffect, useMemo, useSyncExternalStore } from 'react'
import { useProjectsStore, type ProjectWithWorkspaces } from '@/stores/projects'
import { activityStore, workspaceRollup, type ScopeActivity } from '@/stores/activity'
import { rowsOfWorkspace } from '@/stores/activity-index'
import type { ActivityRow } from '@/stores/session-events'
import { primaryScope, LOCAL_SCOPE_LABEL } from '@/kessel/server-scope'
import { rollupShowsNeedsYouRing } from '@/components/AgentStatus/useNeedsYouRing'
import { workingAgents } from '@/lib/agent-retire'
import { useConnectHostStore, type ActiveHost, type ConnectHost } from '@/stores/connect-host'
import { connectedLoginHeld } from '@/lib/connected-login'
import { activeHomeHostKey, findWorkspaceForRow, homeAddress, parseHomeAddress } from '@/lib/home-address'
import type { AgentRollupInput } from '@/lib/agent-status'
import { useHomesStore, type Home, type HomeRow } from '@/stores/homes'
import { grokBotIdFromAddress } from '@/lib/grokbots'
import { isHomeChatRow } from '@/lib/home-chat/address'
import { displayRows } from '@/lib/home-row-order'
import { railServerLabel } from '@/lib/desktop-mode/sidebar-tiles'
import { LOCAL_HOME_HOST, savedHostForKey } from '@/lib/host-key'
import { hostPool } from '@/lib/host-pool-instance'
import { roleAllowsRoom, type HostEntry } from '@/lib/host-pool'
import { summaryRollup } from '@/lib/home-agent-status'
import { rowOnItsServer, type PresenceActivity } from '@/lib/home-status'
import { isWebClient } from '@/lib/is-web'
import { usePageViewStore } from '@/stores/page-view'
import { useSettingsStore } from '@/stores/settings'
import { answerStandsMs, homeInFront } from './pace'
import { noteUnknownAgents, stalledNames, useStalledNamesStore } from './stalled-names'

/** A summary's time may be this far ahead of the clock and still count. */
const SKEW_MS = 5_000

/** One agent that needs you. */
export interface StalledAgent {
  /** `${hostKey}|${projectId}`: stable while the agent stands still. */
  key: string
  /** Its server, as Home keys it (`lib/host-key`'s `homeHostKey`). */
  hostKey: string
  /** Its id on its server. */
  projectId: string
  name: string
  /** Its folder on its server; null when that server doesn't say. */
  path: string | null
  /** Its server's name, as Home's rows write it. */
  serverLabel: string
  /** Its picture, as Home's rows have it: its colour (`#rrggbb`), its icon
   *  (a URL or data URL) and its Home address (`handle::host`, the key of
   *  Home's picture cache). Null where unknown. */
  avatar: { color: string | null; iconUrl: string | null; address: string | null }
  /** The Home group it is a row of (the group shown first), or null. */
  homeGroup: string | null
  /** Since when it waits (ms); null when the server doesn't say. */
  since: number | null
  /** What it waits for; null when the server doesn't say. */
  on: 'permission' | 'question' | null
  /** Which terminal asks: its attach name, its name as the Sessions menu
   *  writes it, and whether it is a sidecar. Null: not known (the main
   *  chat, or a server that doesn't say). */
  session: { agentName: string; name: string | null; sidecar: boolean } | null
}

/** THE rule: does this rollup stand for an agent that needs you? */
export function stalledByRollup(rollup: AgentRollupInput | null): boolean {
  return rollupShowsNeedsYouRing(rollup)
}

export interface StalledInputs {
  now: number
  activeHost: ActiveHost
  hosts: readonly ConnectHost[]
  restrictedHosts: readonly string[]
  /** The window's server's agents and its live activity. */
  projects: readonly ProjectWithWorkspaces[]
  activity: Pick<ScopeActivity, 'rows' | 'workspaces'>
  homes: readonly Home[]
  selectedId: string | null
  /** What Home's own checks put in the pool, by server. */
  entries: Readonly<Record<string, HostEntry | undefined>>
  /** The pool's auth word is about the login held now. */
  authIsForLogin: (hostKey: string) => boolean
  /** The web page: it reaches its own server only. */
  web: boolean
  /** Home is in front: its pace. */
  homeInFront: boolean
  /** A server's own list of its working agents, read with this login. */
  names: (hostKey: string) => Readonly<Record<string, { name: string; path: string | null }>> | null
}

/** Of one agent's sessions whose terminal waits, the one most likely to
 *  really ask: a confirmed wait before an old unconfirmed one, then the
 *  longest wait (one with a time before one without). Null when none waits.
 *  (Where the per-row "stands still" rule takes its place.) */
export function askingRow<R extends Pick<ActivityRow, 'display' | 'waitsOnPerson'>>(rows: readonly R[]): R | null {
  let best: R | null = null
  const sure = (r: R): boolean => r.waitsOnPerson?.confirmed !== false
  const since = (r: R): number | null => r.waitsOnPerson?.since ?? null
  for (const r of rows) {
    if (r.display !== 'waiting') continue
    if (!best) {
      best = r
      continue
    }
    if (sure(r) !== sure(best)) {
      if (sure(r)) best = r
      continue
    }
    const a = since(r)
    const b = since(best)
    if (a !== null && (b === null || a < b)) best = r
  }
  return best
}

/** The session that asks for one agent, with since when and for what. */
function ownWait(activity: StalledInputs['activity'], p: { id: string; path: string }) {
  const r = askingRow(rowsOfWorkspace(activity.rows, { projectId: p.id, path: p.path }))
  return r ? { since: r.waitsOnPerson?.since ?? null, on: r.waitsOnPerson?.on ?? null, agentName: r.agentName } : null
}

/** Home's agent rows, the group shown first: each with its host and group. */
function agentRows(i: Pick<StalledInputs, 'homes' | 'selectedId'>): Array<{ row: HomeRow; host: string; group: string }> {
  const shown = i.homes.find((h) => h.id === i.selectedId) ?? i.homes[0]
  const ordered = shown ? [shown, ...i.homes.filter((h) => h !== shown)] : []
  const out: Array<{ row: HomeRow; host: string; group: string }> = []
  for (const home of ordered) {
    for (const row of displayRows(home)) {
      const parsed = parseHomeAddress(row.address)
      if (!parsed || isHomeChatRow(row) || grokBotIdFromAddress(row.address)) continue
      out.push({ row, host: parsed.host, group: home.id })
    }
  }
  return out
}

const ENDED: ReadonlySet<string> = new Set(['signin-required', 'kicked', 'rotate-required'])

/** A login on another server that may be read now and may open its agents
 *  (this computer's needs none). */
function readable(i: StalledInputs, hostKey: string): boolean {
  const entry = i.entries[hostKey]
  if (!roleAllowsRoom(entry?.role ?? null)) return false
  if (hostKey === LOCAL_HOME_HOST) return true
  const saved = savedHostForKey(i.hosts as ConnectHost[], hostKey)
  if (!saved || saved.token.length === 0 || i.restrictedHosts.includes(saved.id)) return false
  const auth = entry?.auth
  return !(auth !== undefined && ENDED.has(auth) && i.authIsForLogin(hostKey))
}

/** When this server's last summary stops standing (ms), or null when it
 *  doesn't stand (none, no time, from the future, too old). */
function standsUntil(i: StalledInputs, hostKey: string): number | null {
  const at = i.entries[hostKey]?.activityAt
  if (typeof at !== 'number' || !Number.isFinite(at) || at > i.now + SKEW_MS) return null
  const until = at + answerStandsMs(i.homeInFront)
  return i.now <= until ? until : null
}

/** Which server a key is, once it has answered: the instance its
 *  /boot-status names; one that answered without (an older server) is a
 *  server of its own. Null until it has answered. */
function serverOf(i: StalledInputs, key: string): string | null {
  const boot = i.entries[key]?.boot
  if (!boot) return null
  return boot.instanceId ? `id:${boot.instanceId}` : `key:${key}`
}

/** The other servers to read: with an agent row in Home, readable, each
 *  server once, never the window's own under another key. One that hasn't
 *  answered yet is left out, and so is every other one while the window's
 *  own server hasn't (the loop asks it first). */
export function serversToRead(i: StalledInputs): string[] {
  if (i.web) return []
  const windowKey = activeHomeHostKey(i.activeHost)
  const windowServer = serverOf(i, windowKey)
  if (windowServer === null) return []
  const seen = new Set<string>([windowServer])
  const out: string[] = []
  for (const { host } of agentRows(i)) {
    if (host === windowKey || out.includes(host) || !readable(i, host)) continue
    const server = serverOf(i, host)
    if (server === null || seen.has(server)) continue
    seen.add(server)
    out.push(host)
  }
  return out
}

/** Longest wait first, those without a time after them; then by key. */
export function byWait(a: StalledAgent, b: StalledAgent): number {
  if (a.since !== null && b.since !== null && a.since !== b.since) return a.since - b.since
  if (a.since !== null && b.since === null) return -1
  if (a.since === null && b.since !== null) return 1
  return a.key < b.key ? -1 : a.key > b.key ? 1 : 0
}

/** The list, from plain store values. */
export function stalledAgentsOf(i: StalledInputs): StalledAgent[] {
  const out: StalledAgent[] = []
  // The window's own login ended (signed out, expired, a temporary
  // password, another person signing in): nothing at all.
  if (!connectedLoginHeld({ activeHost: i.activeHost, restrictedHosts: i.restrictedHosts as string[] })) return out
  const windowKey = activeHomeHostKey(i.activeHost)
  const rows = agentRows(i)
  const here = railServerLabel(i.activeHost, LOCAL_SCOPE_LABEL) ?? ''
  const agents = workingAgents(i.projects as ProjectWithWorkspaces[])
  const ownRow = new Map<string, { address: string; group: string }>()
  for (const r of rows) {
    if (r.host !== windowKey) continue
    const ws = findWorkspaceForRow(agents, r.row)
    if (ws && !ownRow.has(ws.id)) ownRow.set(ws.id, { address: r.row.address, group: r.group })
  }
  for (const p of agents) {
    if (!stalledByRollup(workspaceRollup(i.activity, { projectId: p.id, path: p.path }))) continue
    const wait = ownWait(i.activity, p)
    const inHome = ownRow.get(p.id)
    out.push({
      key: `${windowKey}|${p.id}`,
      hostKey: windowKey,
      projectId: p.id,
      name: p.name,
      path: p.path,
      serverLabel: here,
      avatar: { color: p.color ?? null, iconUrl: p.iconUrl ?? null, address: inHome?.address ?? (p.handle ? homeAddress(p.handle, windowKey) : null) },
      homeGroup: inHome?.group ?? null,
      since: wait?.since ?? null,
      on: wait?.on ?? null,
      // The main chat's agent name is its project id; any other is a
      // session of its own (a sidecar, a heartbeat, another tab).
      session: wait && wait.agentName !== p.id ? { agentName: wait.agentName, name: null, sidecar: true } : null,
    })
  }
  // Home's servers: what Home's checks brought.
  for (const hostKey of serversToRead(i)) {
    const label = hostKey === LOCAL_HOME_HOST ? 'This computer' : (savedHostForKey(i.hosts as ConnectHost[], hostKey)?.label ?? hostKey)
    const byId = homeRowsById(i, rows, hostKey)
    const listed = i.names(hostKey)
    for (const a of standingWaits(i, hostKey)) {
      const inHome = byId.get(a.workspaceId)
      const fromList = listed?.[a.workspaceId] ?? null
      // No Home row and its server's list not read yet (or retired there):
      // shown once the list names it.
      if (!inHome && !fromList) continue
      out.push({
        key: `${hostKey}|${a.workspaceId}`,
        hostKey,
        projectId: a.workspaceId,
        name: inHome?.row.label ?? fromList!.name,
        path: fromList?.path ?? null,
        serverLabel: label,
        avatar: { color: null, iconUrl: null, address: inHome?.row.address ?? null },
        homeGroup: inHome?.group ?? null,
        since: a.waitsOnPerson?.since ?? null,
        on: a.waitsOnPerson?.on ?? null,
        session: null,
      })
    }
  }
  return out.sort(byWait)
}

/** One of Home's servers' Home rows, by the id that server gives each. */
function homeRowsById(i: StalledInputs, rows: ReturnType<typeof agentRows>, hostKey: string): Map<string, { row: HomeRow; group: string }> {
  const presence = i.entries[hostKey]?.presence
  const byId = new Map<string, { row: HomeRow; group: string }>()
  for (const r of rows) {
    if (r.host !== hostKey) continue
    const id = rowOnItsServer(r.row, presence).workspaceId
    if (id && !byId.has(id)) byId.set(id, { row: r.row, group: r.group })
  }
  return byId
}

/** What a server's last summary says waits, while it stands. */
function standingWaits(i: StalledInputs, hostKey: string): PresenceActivity[] {
  if (standsUntil(i, hostKey) === null) return []
  return ((i.entries[hostKey]?.activity ?? []) as PresenceActivity[]).filter((a) => stalledByRollup(summaryRollup(a)))
}

/** The ids Home's servers say wait that no Home row and no list names yet,
 *  with the time of the summary that said so (a new one asks again after a
 *  failed read). */
export function unknownStalledIds(i: StalledInputs): Array<{ hostKey: string; ids: string[]; at: number | null }> {
  if (!connectedLoginHeld({ activeHost: i.activeHost, restrictedHosts: i.restrictedHosts as string[] })) return []
  const rows = agentRows(i)
  const out: Array<{ hostKey: string; ids: string[]; at: number | null }> = []
  for (const hostKey of serversToRead(i)) {
    const byId = homeRowsById(i, rows, hostKey)
    const listed = i.names(hostKey)
    const ids = standingWaits(i, hostKey)
      .filter((a) => !byId.has(a.workspaceId) && !listed?.[a.workspaceId])
      .map((a) => a.workspaceId)
    if (ids.length > 0) out.push({ hostKey, ids, at: i.entries[hostKey]?.activityAt ?? null })
  }
  return out
}

/** When the next of the shown rows of another server leaves (its summary
 *  stops standing), or null when none will. */
export function nextExpiry(i: StalledInputs): number | null {
  let next: number | null = null
  for (const hostKey of serversToRead(i)) {
    const until = standsUntil(i, hostKey)
    if (until !== null && (next === null || until < next)) next = until
  }
  return next
}

// ── The hook ──────────────────────────────────────────────────────────────

const NONE: readonly StalledAgent[] = Object.freeze([])

function readInputs(): StalledInputs {
  const c = useConnectHostStore.getState()
  const h = useHomesStore.getState()
  return {
    now: Date.now(),
    activeHost: c.activeHost,
    hosts: c.hosts,
    restrictedHosts: c.restrictedHosts ?? [],
    projects: useProjectsStore.getState().projects,
    activity: activityStore(primaryScope()).getState(),
    homes: h.homes,
    selectedId: h.selectedId,
    entries: hostPool.store.getState().entries,
    authIsForLogin: (k) => hostPool.authIsForLogin(k),
    web: isWebClient(),
    homeInFront: homeInFront(),
    names: stalledNames,
  }
}

/** The stores it reads, and one timer to the next row's leaving (none when
 *  nothing will leave), so a summary grows old without anything else
 *  changing. */
function subscribe(onChange: () => void): () => void {
  let timer: ReturnType<typeof setTimeout> | null = null
  const schedule = (): void => {
    if (timer !== null) clearTimeout(timer)
    timer = null
    const next = nextExpiry(readInputs())
    if (next === null) return
    timer = setTimeout(() => {
      timer = null
      onChange()
      schedule()
    }, Math.max(0, next - Date.now()) + 1)
  }
  const changed = (): void => {
    onChange()
    schedule()
  }
  const offs = [
    useConnectHostStore.subscribe(changed),
    useHomesStore.subscribe(changed),
    useProjectsStore.subscribe(changed),
    activityStore(primaryScope()).subscribe(changed),
    hostPool.store.subscribe(changed),
    useStalledNamesStore.subscribe(changed),
    usePageViewStore.subscribe(changed),
    useSettingsStore.subscribe(changed),
  ]
  schedule()
  return () => {
    if (timer !== null) clearTimeout(timer)
    for (const off of offs) off()
  }
}

/** The ids no Home row or list names yet, one string. */
function unknownSnapshot(): string {
  const u = unknownStalledIds(readInputs())
  return u.length === 0 ? '' : JSON.stringify(u)
}

/** One string for the list: React redraws only when it changes. */
function snapshot(): string {
  const list = stalledAgentsOf(readInputs())
  return list.length === 0 ? '' : JSON.stringify(list)
}

/** The agents that need you now, longest wait first (those without a time
 *  after them); the same array while nothing changed. */
export function useStalledAgents(): readonly StalledAgent[] {
  // Agents no Home row names: their server's list, read once per login.
  const unknown = useSyncExternalStore(subscribe, unknownSnapshot, unknownSnapshot)
  useEffect(() => {
    if (!unknown) return
    for (const u of JSON.parse(unknown) as Array<{ hostKey: string; ids: string[] }>) noteUnknownAgents(u.hostKey, u.ids)
  }, [unknown])
  const key = useSyncExternalStore(subscribe, snapshot, snapshot)
  return useMemo(() => (key ? (Object.freeze(JSON.parse(key)) as readonly StalledAgent[]) : NONE), [key])
}
