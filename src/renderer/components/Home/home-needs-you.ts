// Who needs you in Home: the rows of the selected group whose needs-you ring
// the open Home sidebar would show, by the name it shows, in its order. For
// what shows Home while its sidebar is collapsed (the peek's edge line and
// its tip, any other collapsed style), so a row needing somebody is never
// shown nowhere.
//
// The same facts the open sidebar's rings read, from the stores (no request
// of its own, no poll): an agent of this server by its activity
// (`rollupShowsNeedsYouRing`, as its row); another server's agent by that
// server's summary and its open room (`computeRowStatus` and
// `remoteAgentStatus`, as other-row-facts); a Grok Bot by its row's status
// (`computeRowStatus`: what its server last listed, unless that server is
// offline, signed out, out of reach or has Grok Bots off); and, for an
// agent, the cards waiting on you. People and
// channels have no ring.

import { useCallback, useSyncExternalStore } from 'react'
import { useHomesStore, selectedHome, type Home } from '@/stores/homes'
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
import { roomRowActivity } from '@/lib/home-status'
import { showsNeedsYouRing } from '@/lib/agent-status'
import { displayRows } from '@/lib/home-row-order'
import { rollupShowsNeedsYouRing } from '@/components/AgentStatus/useNeedsYouRing'
import { computeRowStatus, sameServerAsLabel } from './home-room'

/** The stores read, at one moment. */
export interface HomeNeedsYouInputs {
  home: Home
  connect: Pick<ReturnType<typeof useConnectHostStore.getState>, 'activeHost' | 'hosts' | 'connectionStatus'>
  projects: ReturnType<typeof useProjectsStore.getState>['projects']
  /** This window's server's activity view. */
  activity: ScopeActivity
  entries: ReturnType<typeof hostPool.store.getState>['entries']
  rooms: ReturnType<typeof homeRooms.store.getState>['entries']
  grok: ReturnType<typeof useGrokBotsStore.getState>['byHost']
  /** This window's server's unread and waiting counts. */
  unread: Pick<ReturnType<typeof useUnreadStore.getState>, 'byKey'>
}

/** The names of the selected group's rows whose ring the open sidebar
 *  would show, in its order (pins first). */
export function homeNeedsYouNames(i: HomeNeedsYouInputs): string[] {
  const connectedKey = activeHomeHostKey(i.connect.activeHost)
  const connected = i.connect.connectionStatus === 'connected'
  const out: string[] = []
  for (const row of displayRows(i.home)) {
    if (isHomeChatRow(row)) continue
    const parsed = parseHomeAddress(row.address)
    const hostKey = parsed?.host ?? ''
    const entry = i.entries[hostKey]
    const grokId = grokBotIdFromAddress(row.address)
    if (grokId) {
      // Its row's own status: its server offline, signed out, no access, or
      // Grok Bots off there wins over what the server last listed.
      const { status } = computeRowStatus(row, {
        activeHost: i.connect.activeHost,
        hosts: i.connect.hosts,
        connectionStatus: i.connect.connectionStatus,
        projects: i.projects,
        entry,
        sameServerAs: sameServerAsLabel(i.home, i.connect.hosts, i.entries, hostKey),
        grok: i.grok[hostKey],
      })
      if (status.kind === 'permission') out.push(grokAgentOn(i.grok[hostKey], grokId)?.name ?? row.label)
      continue
    }
    // An agent of this server: its row is today's Agents row.
    const ws = parsed && connected && hostKey === connectedKey ? findWorkspaceForRow(i.projects, row) : null
    if (ws) {
      if (rollupShowsNeedsYouRing(workspaceRollup(i.activity, { projectId: ws.id, path: ws.path })) || (threadSumForProject(i.unread, ws.id)?.waiting ?? 0) > 0) out.push(ws.name)
      continue
    }
    // Another server's agent (or one gone from this server).
    const room = i.rooms[row.address]?.room ?? null
    const view = room ? room.activityView.getState() : null
    const { status } = computeRowStatus(row, {
      activeHost: i.connect.activeHost,
      hosts: i.connect.hosts,
      connectionStatus: i.connect.connectionStatus,
      projects: i.projects,
      entry,
      sameServerAs: sameServerAsLabel(i.home, i.connect.hosts, i.entries, hostKey),
      roomActivity: room && view ? roomRowActivity(view, room.cwd()) : null,
      grok: i.grok[hostKey],
    })
    const agent = remoteAgentStatus({
      status,
      row,
      activity: entry?.activity ?? null,
      room: room && view ? roomFactsOf(view, room.cwd()) : null,
      serverLiveBusy: entry?.boot?.features.includes('activity-live-busy') ?? false,
    })
    const badges = remoteRowBadges({
      status,
      row,
      activity: entry?.activity ?? null,
      serverReports: entry?.boot?.features.includes('agent-unread-tickets-v1') ?? false,
    })
    if (showsNeedsYouRing(agent) || (badges?.waiting ?? 0) > 0) out.push(row.label)
  }
  return out
}

function readInputs(scope: Pick<ServerScope, 'id'>): HomeNeedsYouInputs {
  const c = useConnectHostStore.getState()
  return {
    home: selectedHome(useHomesStore.getState()),
    connect: { activeHost: c.activeHost, hosts: c.hosts, connectionStatus: c.connectionStatus },
    projects: useProjectsStore.getState().projects,
    activity: activityStore(scope).getState(),
    entries: hostPool.store.getState().entries,
    rooms: homeRooms.store.getState().entries,
    grok: useGrokBotsStore.getState().byHost,
    unread: useUnreadStore.getState(),
  }
}

/** React: who needs you in Home, comma separated (empty when nobody), live
 *  on every store it reads and every open room's activity. `scope`: this
 *  window's server (its activity view). */
export function useHomeNeedsYouNames(scope: Pick<ServerScope, 'id'>): string {
  const id = scope.id
  const subscribe = useCallback(
    (onChange: () => void) => {
      // Each open room's activity, followed again when the rooms change.
      let roomOffs: Array<() => void> = []
      const followRooms = (): void => {
        for (const off of roomOffs) off()
        roomOffs = Object.values(homeRooms.store.getState().entries)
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
    },
    [id],
  )
  const read = useCallback(() => homeNeedsYouNames(readInputs({ id })).join(', '), [id])
  return useSyncExternalStore(subscribe, read, read)
}
