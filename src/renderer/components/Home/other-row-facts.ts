// A Home row on another server (or not live here): what its row, rail icon
// and tile all show, from that server's summary, its room and this
// computer's cache. HomeSidebar's row and HomeTiles' tile read it.

import { useMemo } from 'react'
import { useStore } from 'zustand'
import type { HomeRow } from '@/stores/homes'
import { isWebClient } from '@/lib/is-web'
import { parseHomeAddress } from '@/lib/home-address'
import { homeRoomVerdict } from '@/lib/home-room-floor'
import { hostPool } from '@/lib/host-pool-instance'
import { remoteAgentStatus, remoteRowBadges, rowReach } from '@/lib/home-agent-status'
import { primaryScope, scopeForHost, type ServerScope } from '@/kessel/server-scope'
import { useHomeRowAvatar, useHomeRowColor } from '@/lib/home-avatars'
import { useRemoteRoomsPreview } from '@/lib/remote-rooms-preview'
import { homeRooms } from '@/stores/home-rooms'
import { useHomeRowOnScreen } from './home-row-on-screen'
import { useRoomRowFacts, useRowStatus } from './home-room'
import { OTHER_SERVER_AVATAR_COLOR, otherRowOpenTitle } from './HomeSidebar'
import { useConnectHostStore } from '@/stores/connect-host'
import { LOCAL_SCOPE_LABEL } from '@/kessel/server-scope'
import { railServerLabel } from '@/lib/desktop-mode/sidebar-tiles'
import { rowOnItsServer, type RowStatusKind } from '@/lib/home-status'
import { useHomeRowKept } from './home-needs-you'

/** Why an agent that can't be reached can't (its server offline, or the
 *  agent gone from its server), in the words its row's tip and its tile's
 *  tip and name all use; null when it can be. Never an "Open". */
export function unreachableWhy(kind: RowStatusKind, server: string): string | null {
  if (kind === 'offline') return `${server} is offline`
  if (kind === 'not-found') return `gone from ${server}`
  return null
}

export function useOtherRowFacts(row: HomeRow) {
  const { status, place, onConnected } = useRowStatus(row)
  const preview = useRemoteRoomsPreview()
  const isActive = useHomeRowOnScreen(row, null)
  const rowHost = parseHomeAddress(row.address)?.host ?? ''
  const boot = useStore(hostPool.store, (s) => s.entries[rowHost]?.boot ?? null)
  const verdict = homeRoomVerdict(boot)
  const summary = useStore(hostPool.store, (s) => s.entries[rowHost]?.activity ?? null)
  // The row by the id its server gives it (a row kept by its address only).
  const presence = useStore(hostPool.store, (s) => s.entries[rowHost]?.presence ?? null)
  const known = useMemo(() => rowOnItsServer(row, presence), [row, presence])
  // Its server out of reach: what it last said, as the edge keeps it.
  const kept = useHomeRowKept(row, primaryScope())
  const room = useStore(homeRooms.store, (s) => s.entries[row.address]?.room ?? null)
  const roomFacts = useRoomRowFacts(room)
  // plan-agent-status-unify-v1 S4: the same cluster as a connected row.
  const view = useMemo(
    () =>
      remoteAgentStatus({
        status,
        row: known,
        activity: summary,
        room: roomFacts,
        serverLiveBusy: boot?.features.includes('activity-live-busy') ?? false,
      }),
    [status, known, summary, roomFacts, boot],
  )
  // agent-unread-tickets-v1: your unread / waiting on this agent's Threads
  // and its waiting tickets, from that server's summary (read with your
  // login there). An older server reports neither: no badges.
  const badges = useMemo(
    () =>
      remoteRowBadges({
        status,
        row: known,
        activity: summary,
        serverReports: boot?.features.includes('agent-unread-tickets-v1') ?? false,
      }),
    [status, known, summary, boot],
  )
  const reach = rowReach(status.kind)
  const remoteOnWeb = isWebClient() && !onConnected
  // MS83: "No access" rows never open a room.
  const canOpen = !remoteOnWeb && status.kind !== 'not-found' && status.kind !== 'no-access'
  const base = remoteOnWeb
    ? 'Open this agent from the desktop app — the web page has no server switcher'
    : status.kind === 'no-access'
      ? (status.detail ?? `Your login on ${place} cannot open agents there`)
      : status.kind === 'sign-in'
        ? `${status.detail ? `${status.detail} ` : ''}Sign in to ${place} and open ${row.label}`
        : !onConnected
          ? otherRowOpenTitle(preview, verdict, row.label, place)
          : status.kind === 'not-found'
            ? `${row.label} is not on this server any more`
            : `Open ${row.label}`
  // This window's server by name when the row is on it (a gone agent says
  // where it was), else the row's own server.
  const hereName = useConnectHostStore((s) => railServerLabel(s.activeHost, LOCAL_SCOPE_LABEL))
  const why = unreachableWhy(status.kind, place ?? hereName ?? 'this server')
  const said = why === null ? base : status.kind === 'not-found' ? `${row.label} is ${why}` : why
  const title = status.note ? `${said} (${status.note})` : said
  // The agent's picture from this computer's cache (data URL), or null.
  const avatarUrl = useHomeRowAvatar(row.address)
  // The people on this row are that server's: their pictures are the ones
  // that server keeps (0.46.8, per-server pictures), read with its login.
  const peopleScope = useMemo((): ServerScope | null => {
    if (onConnected) return primaryScope()
    if (!rowHost || isWebClient()) return null
    return scopeForHost(rowHost)
  }, [onConnected, rowHost])
  // Its own color (a validated `#rrggbb` from that server's listing), else muted.
  const color = useHomeRowColor(row.address) ?? OTHER_SERVER_AVATAR_COLOR
  return { status, place, hereName, onConnected, isActive, view, badges, kept, reach, canOpen, title, why, avatarUrl, peopleScope, color }
}
