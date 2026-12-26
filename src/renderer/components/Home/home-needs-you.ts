// Who needs you in Home: the rows of every group whose needs-you ring the
// open Home sidebar would show, by the name it shows, each agent once: the
// group shown first, in its order (pins first), then the other groups in
// theirs, each named with its group ("atlas (in Bakery)"). For what shows
// Home while its sidebar is collapsed (the peek's edge line and its tip,
// the group bar's marks), so a row needing somebody is never shown nowhere.
//
// The same facts the open sidebar's rings read, from the stores (no request
// of its own, no poll): an agent of this server by its activity
// (`rollupShowsNeedsYouRing`, as its row); another server's agent by that
// server's summary and its open room (`computeRowStatus` and
// `remoteAgentStatus`, as other-row-facts); a Grok Bot by its row's status
// (`computeRowStatus`: what its server last listed, unless that server is
// signed out, out of your access or has Grok Bots off); and, for an
// agent, the cards waiting on you. People and channels have no ring.
//
// Out of reach for a while (this window's connection reconnecting, another
// server offline, starting or not yet checked again): a row keeps what its
// server last said, as the Server view keeps its agents' last state, until
// the server says otherwise. Signing out of that server, losing access there
// or removing it ends it, and so does a day without a word about its
// activity (KEPT_NEEDS_YOU_MS after its last summary or live update reached
// this client: the pool's `activityAt`, a room's or this window's activity
// `answeredAt`, a Grok Bot list's `at`; a `/boot-status` answer is no word
// about activity). With no such time, or one from the future, nothing is
// kept. Read again on every change the stores write, so on Home's 30 s
// checks, by the clock, so a night asleep counts in full. Nothing is kept
// on disk: the stores it reads start empty with the app.

import { useCallback, useSyncExternalStore } from 'react'
import { useHomesStore, type Home, type HomeRow } from '@/stores/homes'
import { useConnectHostStore } from '@/stores/connect-host'
import { useProjectsStore } from '@/stores/projects'
import { activityStore, workspaceRollup, type ScopeActivity } from '@/stores/activity'
import { useGrokBotsStore, grokAgentOn } from '@/stores/grokbots'
import { threadSumForProject, useUnreadStore } from '@/stores/unread'
import { homeRooms } from '@/stores/home-rooms'
import type { ServerScope } from '@/kessel/server-scope'
import { hostPool } from '@/lib/host-pool-instance'
import { activeHomeHostKey, findWorkspaceForRow, parseHomeAddress } from '@/lib/home-address'
import { isHomeChatRow } from '@/lib/home-chat/address'
import { grokBotIdFromAddress } from '@/lib/grokbots'
import { remoteAgentStatus, remoteRowBadges, roomFactsOf } from '@/lib/home-agent-status'
import { roomRowActivity, rowOnItsServer, type RowStatus, type RowStatusKind } from '@/lib/home-status'
import { showsNeedsYouRing } from '@/lib/agent-status'
import { displayRows } from '@/lib/home-row-order'
import { rollupShowsNeedsYouRing } from '@/components/AgentStatus/useNeedsYouRing'
import { computeRowStatus, sameServerAsLabel } from './home-room'
import { connectedLoginHeld } from '@/lib/connected-login'

/** The stores read, at one moment. */
export interface HomeNeedsYouInputs {
  homes: readonly Home[]
  /** The group shown. */
  selectedId: string
  connect: Pick<ReturnType<typeof useConnectHostStore.getState>, 'activeHost' | 'hosts' | 'connectionStatus'> & {
    restrictedHosts?: readonly string[]
  }
  projects: ReturnType<typeof useProjectsStore.getState>['projects']
  /** This window's server's activity view. */
  activity: ScopeActivity
  entries: ReturnType<typeof hostPool.store.getState>['entries']
  rooms: ReturnType<typeof homeRooms.store.getState>['entries']
  grok: ReturnType<typeof useGrokBotsStore.getState>['byHost']
  /** This window's server's unread and waiting counts. */
  unread: Pick<ReturnType<typeof useUnreadStore.getState>, 'byKey'>
  /** The clock (ms); now when left out. */
  now?: number
}

/** How long a server's last word on who needs you stands while it can't
 *  be asked: a day after it last answered. */
export const KEPT_NEEDS_YOU_MS = 24 * 60 * 60 * 1000

/** A row's server can't be asked right now: what it last said stands. */
const OUT_OF_REACH: ReadonlySet<RowStatusKind> = new Set(['offline', 'starting', 'checking'])

/** One row: the name its row shows, its ring, the cards waiting on you, and
 *  whether these are what its server last said (out of reach now). */
export interface RowNeedsYou {
  name: string
  ring: boolean
  cards: boolean
  kept: boolean
}

const NOBODY = { ring: false, cards: false, kept: false }

/** A clock ahead of ours by this much still counts as now. */
const CLOCK_SKEW_MS = 5 * 60 * 1000

/** May a server's last word about activity stand, while it can't be asked?
 *  Only when it has a time (when it reached this client), less than a day
 *  ago, and not later than now beyond a small skew. */
function lastWordStands(at: unknown, i: HomeNeedsYouInputs): boolean {
  if (typeof at !== 'number' || !Number.isFinite(at)) return false
  const now = i.now ?? Date.now()
  return at <= now + CLOCK_SKEW_MS && now - at < KEPT_NEEDS_YOU_MS
}

const latest = (...ats: unknown[]): number | null => {
  const ok = ats.filter((a): a is number => typeof a === 'number' && Number.isFinite(a))
  return ok.length > 0 ? Math.max(...ok) : null
}

/** Does this row of `home` need you, as the open sidebar's ring says (and
 *  the cards waiting on you)? */
export function homeRowNeedsYou(row: HomeRow, home: Home, i: HomeNeedsYouInputs): RowNeedsYou {
  if (isHomeChatRow(row)) return { name: row.label, ...NOBODY }
  const parsed = parseHomeAddress(row.address)
  const hostKey = parsed?.host ?? ''
  const grokId = grokBotIdFromAddress(row.address)
  const onConnected = !!parsed && hostKey === activeHomeHostKey(i.connect.activeHost)
  // The window's own server with no login (an ended session): what its
  // stores still hold was read by the login that ended, and counts for
  // nothing, agent or Grok Bot.
  if (onConnected && !connectedLoginHeld(i.connect)) return { name: row.label, ...NOBODY }
  // An agent of this server: its row is today's Agents row, read from the
  // activity and the cards, which keep their last state while the
  // connection comes back.
  const ws = onConnected && !grokId ? findWorkspaceForRow(i.projects, row) : null
  if (ws) {
    const kept = i.connect.connectionStatus !== 'connected'
    if (kept && !lastWordStands(i.activity.answeredAt, i)) return { name: ws.name, ...NOBODY }
    const ring = rollupShowsNeedsYouRing(workspaceRollup(i.activity, { projectId: ws.id, path: ws.path }))
    const cards = (threadSumForProject(i.unread, ws.id)?.waiting ?? 0) > 0
    return { name: ws.name, ring, cards, kept }
  }
  const entry = i.entries[hostKey]
  const room = i.rooms[row.address]?.room ?? null
  const view = room ? room.activityView.getState() : null
  const statusWith = (reachable: boolean): RowStatus =>
    computeRowStatus(row, {
      activeHost: i.connect.activeHost,
      hosts: i.connect.hosts,
      // Reachable: as when its server last answered (what it kept).
      connectionStatus: reachable ? 'connected' : i.connect.connectionStatus,
      projects: i.projects,
      entry: reachable && entry ? { ...entry, reach: 'live' } : entry,
      sameServerAs: sameServerAsLabel(home, i.connect.hosts, i.entries, hostKey),
      roomActivity: room && view ? roomRowActivity(view, room.cwd()) : null,
      grok: i.grok[hostKey],
    }).status
  let status = statusWith(false)
  const kept = OUT_OF_REACH.has(status.kind)
  // The last word about it: a Grok Bot's list, else its server's summary
  // or its open room's live activity, whichever came last.
  const lastAt = grokId ? i.grok[hostKey]?.at : latest(entry?.activityAt, view?.answeredAt)
  if (kept && !lastWordStands(lastAt, i)) return { name: row.label, ...NOBODY }
  if (kept) status = statusWith(true)
  if (grokId) {
    const ring = status.kind === 'permission'
    return { name: grokAgentOn(i.grok[hostKey], grokId)?.name ?? row.label, ring, cards: false, kept }
  }
  // Another server's agent (or one gone from this server), by the id its
  // server gives it.
  const known = rowOnItsServer(row, entry?.presence)
  const ring = showsNeedsYouRing(
    remoteAgentStatus({
      status,
      row: known,
      activity: entry?.activity ?? null,
      room: room && view ? roomFactsOf(view, room.cwd()) : null,
      serverLiveBusy: entry?.boot?.features.includes('activity-live-busy') ?? false,
    }),
  )
  const badges = remoteRowBadges({
    status,
    row: known,
    activity: entry?.activity ?? null,
    serverReports: entry?.boot?.features.includes('agent-unread-tickets-v1') ?? false,
  })
  return { name: row.label, ring, cards: (badges?.waiting ?? 0) > 0, kept }
}

/** Who needs you in Home: their names (the group shown first; one in
 *  another group says which), and the other groups that hold one. */
export function homeNeedsYou(i: HomeNeedsYouInputs): { names: string[]; groups: string[] } {
  const shown = i.homes.find((h) => h.id === i.selectedId) ?? i.homes[0]
  const ordered = shown ? [shown, ...i.homes.filter((h) => h !== shown)] : []
  const seen = new Map<string, boolean>()
  const names: string[] = []
  const groups: string[] = []
  for (const home of ordered) {
    for (const row of displayRows(home)) {
      let needs = seen.get(row.address)
      if (needs === undefined) {
        const r = homeRowNeedsYou(row, home, i)
        needs = r.ring || r.cards
        seen.set(row.address, needs)
        if (needs) names.push(home === shown ? r.name : `${r.name} (in ${home.name})`)
      }
      if (needs && home !== shown && !groups.includes(home.id)) groups.push(home.id)
    }
  }
  return { names, groups }
}

/** The names of every group's rows whose ring the open sidebar would show. */
export function homeNeedsYouNames(i: HomeNeedsYouInputs): string[] {
  return homeNeedsYou(i).names
}

/** What the hooks below read, from the app's stores now. */
export function readHomeNeedsYouInputs(scope: Pick<ServerScope, 'id'>): HomeNeedsYouInputs {
  const c = useConnectHostStore.getState()
  const h = useHomesStore.getState()
  return {
    homes: h.homes,
    selectedId: h.selectedId,
    connect: { activeHost: c.activeHost, hosts: c.hosts, connectionStatus: c.connectionStatus, restrictedHosts: c.restrictedHosts },
    projects: useProjectsStore.getState().projects,
    activity: activityStore(scope).getState(),
    entries: hostPool.store.getState().entries,
    rooms: homeRooms.store.getState().entries,
    grok: useGrokBotsStore.getState().byHost,
    unread: useUnreadStore.getState(),
  }
}

/** Follows every store these read and the open rooms' activity (`room`:
 *  only that row's room). */
function subscribeTo(id: string, onChange: () => void, room?: string): () => void {
  let roomOffs: Array<() => void> = []
  const followRooms = (): void => {
    for (const off of roomOffs) off()
    const entries = homeRooms.store.getState().entries
    roomOffs = (room !== undefined ? [entries[room]] : Object.values(entries))
      .map((e) => e?.room ?? null)
      .filter((r): r is NonNullable<typeof r> => r !== null)
      .map((r) => r.activityView.subscribe(onChange))
  }
  followRooms()
  const offs = [
    useHomesStore.subscribe(onChange),
    useConnectHostStore.subscribe(onChange),
    useProjectsStore.subscribe(onChange),
    activityStore({ id }).subscribe(onChange),
    hostPool.store.subscribe(onChange),
    useGrokBotsStore.subscribe(onChange),
    useUnreadStore.subscribe(onChange),
    homeRooms.store.subscribe(() => {
      followRooms()
      onChange()
    }),
  ]
  return () => {
    for (const off of [...offs, ...roomOffs]) off()
  }
}

const NO_SUBSCRIPTION = (): (() => void) => () => {}
const NOTHING = (): string => ''

/** One string from the stores, live: React redraws only when it changes.
 *  No server (`id` null): nothing, and nothing followed. */
function useHomeString(id: string | null, read: (i: HomeNeedsYouInputs) => string, room?: string): string {
  const subscribe = useCallback((onChange: () => void) => (id === null ? NO_SUBSCRIPTION() : subscribeTo(id, onChange, room)), [id, room])
  const snapshot = useCallback(() => (id === null ? NOTHING() : read(readHomeNeedsYouInputs({ id }))), [id, read])
  return useSyncExternalStore(subscribe, snapshot, snapshot)
}

const namesOf = (i: HomeNeedsYouInputs): string => homeNeedsYou(i).names.join(', ')
const groupsOf = (i: HomeNeedsYouInputs): string => homeNeedsYou(i).groups.join('\n')

/** React: who needs you in Home, comma separated (empty when nobody).
 *  `scope`: this window's server (its activity view). */
export function useHomeNeedsYouNames(scope: Pick<ServerScope, 'id'>): string {
  return useHomeString(scope.id, namesOf)
}

/** React: the groups other than the one shown that hold somebody who needs
 *  you, by id, one a line. `scope`: this window's server (null: none). */
export function useHomeGroupsNeedingYou(scope: Pick<ServerScope, 'id'> | null): string {
  return useHomeString(scope?.id ?? null, groupsOf)
}

/** React: what a row out of reach keeps from its server's last word (its
 *  ring, and cards waiting on you), so the row and the edge agree; nothing
 *  while its server answers (the row reads that itself). */
export function useHomeRowKept(row: HomeRow, scope: Pick<ServerScope, 'id'>): { ring: boolean; cards: boolean } {
  const read = useCallback(
    (i: HomeNeedsYouInputs): string => {
      const home = i.homes.find((h) => h.rows.some((r) => r.address === row.address)) ?? i.homes[0]
      const r = home ? homeRowNeedsYou(row, home, i) : null
      return r?.kept ? `${r.ring ? 'ring' : ''}|${r.cards ? 'cards' : ''}` : '|'
    },
    [row],
  )
  const kept = useHomeString(scope.id, read, row.address)
  return { ring: kept.startsWith('ring'), cards: kept.endsWith('cards') }
}
