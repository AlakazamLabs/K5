// Home's agents as tiles (the person's tiles or list choice,
// lib/agents-view.ts): the Server view's tile (DesktopMode/SidebarTile.tsx)
// for every kind of Home row, in Home's own sidebar and rail, with or
// without Desktop mode.
//
//   - Open (`HomeTileGrid`): the group's first nine entries in Home's order
//     (pins first, lib/home-row-order) as the phone's Home grid, under the
//     list's own Pinned and Agents captions; HomeSidebar draws the rest as
//     its rows. Tiles carry no pin mark; a pinned entry past the nine keeps
//     its row's.
//   - Collapsed (`HomeRailTiles`): every entry as a tile in one column, the
//     pins first under a short rule, as the rail's icons were.
//
// An agent on this window's server is the Server view's tile itself. An
// agent on another server reads its row's facts (other-row-facts.ts) and
// always wears its server's pill: this is where the pill tells servers
// apart. This server's agents wear its pill while several servers are in
// play (`showHereChip`). People wear the same picture without the agents'
// marks; a channel its # or lock on the picture.

import { memo, useEffect, useMemo, type CSSProperties } from 'react'
import { useHomesStore, type Home, type HomeRow } from '@/stores/homes'
import { useConnectHostStore } from '@/stores/connect-host'
import { useProjectsStore, type ProjectWithWorkspaces } from '@/stores/projects'
import { useHomeChatHost, homeChatRowBadge, homeChatRowInviteOnly, refreshHomeChatPeople } from '@/stores/home-chat'
import { useGrokBotsStore } from '@/stores/grokbots'
import { activeHomeHostKey, findWorkspaceForRow, parseHomeAddress } from '@/lib/home-address'
import { homeChatTarget, isHomeChatRow } from '@/lib/home-chat/address'
import { matchesElsewhere } from '@/lib/home-chat/people'
import { grokBotIdFromAddress, isGrokBotAddress } from '@/lib/grokbots'
import { useHomeRowAvatar, useHomeRowColor } from '@/lib/home-avatars'
import { openHomeRow } from '@/lib/home-open'
import { isWebClient } from '@/lib/is-web'
import { showContextMenu } from '@/lib/context-menu'
import { moveToGroupItem, runMoveToGroup } from './groups/move-to-group'
import { removeFromGroupLabel } from './groups/group-copy'
import { isPinned } from '@/lib/home-row-order'
import { LOCAL_SCOPE_LABEL } from '@/kessel/server-scope'
import { showsNeedsYouRing } from '@/lib/agent-status'
import { TILE_COUNT } from '@/lib/agents-view'
import {
  BASE_PICTURE,
  GRID_COLS,
  TILE_LETTER_SCALE,
  gridLayout,
  railPicture,
  railServerLabel,
  dropMarkAt,
  readingOrderGap,
  tileMark,
  tileMetrics,
  type TileMetrics,
  type ZoneItemBox,
} from '@/lib/desktop-mode/sidebar-tiles'
import { AgentTile, TileView, useWidth } from '@/components/DesktopMode/SidebarTile'
import ProjectAvatar, { cachedProjectIcon } from '@/components/Sidebar/ProjectAvatar'
import { HomeChatChannelGlyph, HomeChatPersonAvatar } from '@/components/HomeChat/HomeChatGlyphs'
import { homeChatRowMenu, homeChatWhy, openHomeChatRow, usePeopleByHost } from '@/components/HomeChat/HomeChatRow'
import { serverLabelFor } from '@/components/HomeChat/serverLabel'
import { chamferCutFor } from '@/components/Thread/chamfer'
import { NAV_ROW_TEXT_INSET, RowDropLine, type RowDragReorder } from '@/components/Sidebar/row-drag-reorder'
import { HomeRowCaption } from './groups/HomeRowCaption'
import { useHomeRowOnScreen } from './home-row-on-screen'
import { useOtherRowFacts } from './other-row-facts'
import { OTHER_SERVER_AVATAR_COLOR, homeRowContextMenu, openOtherHomeRow } from './HomeSidebar'

/** This server's agents wear its pill once more than one server is in play:
 *  another server's row anywhere in the person's Homes, or more than one
 *  server saved (the phone's rule: remote rows always say their server). */
export function showHereChip(rowHosts: ReadonlySet<string>, savedServers: number): boolean {
  return rowHosts.size > 1 || savedServers > 1
}

/** This window's server's name for its agents' pills, or null (no pill). */
function useHereChip(): string | null {
  const active = useConnectHostStore((s) => s.activeHost)
  const saved = useConnectHostStore((s) => s.hosts.length)
  const homes = useHomesStore((s) => s.homes)
  const several = useMemo(() => {
    const hosts = new Set<string>()
    for (const h of homes) for (const r of h.rows) {
      const host = parseHomeAddress(r.address)?.host
      if (host) hosts.add(host)
    }
    return showHereChip(hosts, saved)
  }, [homes, saved])
  return several ? railServerLabel(active, LOCAL_SCOPE_LABEL) : null
}

/** How a tile is drawn here: its sizes and its column's width. */
interface TileBox {
  m: TileMetrics
  width: number
  nameGap: number
  padY: number
  /** The collapsed rail: no orange (TileView's `rail`). */
  rail?: boolean
}

/** The workspace on this window's server a Home row is, or null. */
function useHereWorkspace(row: HomeRow): ProjectWithWorkspaces | null {
  const connectedKey = useConnectHostStore((s) => activeHomeHostKey(s.activeHost))
  const connected = useConnectHostStore((s) => s.connectionStatus === 'connected')
  const projects = useProjectsStore((s) => s.projects)
  if (!connected || isHomeChatRow(row) || isGrokBotAddress(row.address)) return null
  return parseHomeAddress(row.address)?.host === connectedKey ? findWorkspaceForRow(projects, row) : null
}

// ── One Home row as a tile ───────────────────────────────────────────────

function HomeRowTile({ home, row, box, hereChip }: { home: Home; row: HomeRow; box: TileBox; hereChip: string | null }): React.JSX.Element {
  if (isHomeChatRow(row)) return <ChatTile home={home} row={row} box={box} hereChip={hereChip} />
  if (isGrokBotAddress(row.address)) return <GrokTile home={home} row={row} box={box} hereChip={hereChip} />
  return <AgentRowTile home={home} row={row} box={box} hereChip={hereChip} />
}

function AgentRowTile({ home, row, box, hereChip }: { home: Home; row: HomeRow; box: TileBox; hereChip: string | null }): React.JSX.Element {
  const ws = useHereWorkspace(row)
  const selected = useHomeRowOnScreen(row, ws)
  if (ws) {
    return (
      <AgentTile
        project={ws}
        {...box}
        named
        selected={selected}
        server={hereChip}
        attrs={{ 'data-home-tile': row.address }}
        // As ⌘N and the rail: the main area back from a room or chat, then
        // the workspace.
        onOpen={() => void openHomeRow(row)}
        onContextMenu={(e) => void homeRowContextMenu(e, home, row)}
      />
    )
  }
  return <OtherAgentTile home={home} row={row} box={box} hereChip={hereChip} />
}

/** An agent on another server (or not live here): its server's facts. */
function OtherAgentTile({ home, row, box, hereChip }: { home: Home; row: HomeRow; box: TileBox; hereChip: string | null }): React.JSX.Element {
  const f = useOtherRowFacts(row)
  const mark = tileMark(f.view)
  const unread = f.badges && (f.badges.unread > 0 || f.badges.waiting > 0) ? { count: f.badges.unread, muted: !!f.badges.muted, waiting: f.badges.waiting } : null
  return (
    <TileView
      id={row.address}
      name={row.label}
      {...box}
      named
      mark={mark}
      markTitle={mark === 'working' ? f.view.workingTitle || 'Working' : f.view.title}
      unread={unread}
      needsYou={showsNeedsYouRing(f.view)}
      selected={f.isActive}
      dimmed={f.status.kind === 'offline' || f.status.kind === 'not-found'}
      // A gone agent of this server keeps this server's pill, as its
      // neighbours do, so the names share one line.
      server={f.place ?? (f.status.kind === 'not-found' ? hereChip : null)}
      color={f.color}
      why={f.why}
      action={f.title}
      attrs={{ 'data-home-tile': row.address, 'data-row-status': f.status.kind }}
      onOpen={() => {
        if (f.canOpen) openOtherHomeRow(row, f.status.kind)
      }}
      onContextMenu={(e) => void homeRowContextMenu(e, home, row)}
      avatar={
        <ProjectAvatar
          projectPath={`home:${row.address}`}
          projectName={row.label}
          projectColor={f.color}
          iconUrl={f.avatarUrl}
          size={box.m.picture}
          letterScale={TILE_LETTER_SCALE}
          fetchIcon={false}
          tile
        />
      }
    />
  )
}

/** A person or a channel: the same picture, no agent marks (no status, no
 *  needs-you ring); unread as the plain dot. */
function ChatTile({ home, row, box, hereChip }: { home: Home; row: HomeRow; box: TileBox; hereChip: string | null }): React.JSX.Element | null {
  const target = homeChatTarget(row)
  const hostKey = target?.hostKey ?? null
  const host = useHomeChatHost(hostKey)
  const selected = useHomeRowOnScreen(row, null)
  const connectedKey = useConnectHostStore((s) => activeHomeHostKey(s.activeHost))
  const hosts = useConnectHostStore((s) => s.hosts)
  const peopleByHost = usePeopleByHost()
  // As its row: a person's tile reads that server's people (their picture,
  // name and colour, and "Also on").
  const personKind = target?.kind === 'person'
  const chatOn = !!host?.status?.on
  useEffect(() => {
    if (hostKey && personKind && chatOn) void refreshHomeChatPeople(hostKey)
  }, [hostKey, personKind, chatOn])
  if (!target || !hostKey) return null
  const person = target.kind === 'person' ? (host?.people?.people.find((p) => p.ext === target.ext) ?? null) : null
  const name = person?.displayName ?? row.label
  const also = person ? matchesElsewhere(person, hostKey, peopleByHost) : []
  const badge = homeChatRowBadge(host, target)
  const inviteOnly = homeChatRowInviteOnly(host, target)
  const noChat = host?.status !== null && host?.status !== undefined && !host.status.on
  const greyed = !!host?.statusError || noChat || host?.summary?.chat === 'unavailable'
  const place = serverLabelFor(hostKey, hosts)
  // As its row: another server's always; a person on more than one of your
  // servers too; else this server's while several are in play.
  const server = hostKey !== connectedKey || also.length > 0 ? place : hereChip
  const size = box.m.picture
  return (
    <TileView
      id={row.address}
      name={name}
      {...box}
      named
      mark={null}
      unread={badge.kind === 'none' ? null : { count: badge.kind === 'count' ? badge.n : 1, muted: false }}
      needsYou={false}
      selected={selected}
      dimmed={greyed}
      why={homeChatWhy(host, place)}
      server={server}
      action={target.kind === 'person' ? null : inviteOnly ? 'Invite-only channel' : 'Channel'}
      attrs={{ 'data-home-tile': row.address, 'data-home-tile-chat': target.kind }}
      onOpen={() => {
        if (!noChat) openHomeChatRow(row)
      }}
      onContextMenu={(e) => void homeChatRowMenu(e, home, row, target, also, hosts)}
      avatar={
        target.kind === 'person' ? (
          <HomeChatPersonAvatar username={person?.username ?? row.label} name={name} picture={person?.picture ?? null} size={size} tile />
        ) : (
          // `#` open, a lock invite-only, on the picture's own field.
          <span
            aria-hidden="true"
            data-k2-chamfer="surface"
            data-k2-avatar=""
            data-tile-avatar="letter"
            className="relative inline-flex flex-shrink-0 items-center justify-center bg-[var(--color-bg-elevated)] text-[var(--color-text-secondary)]"
            style={{ width: size, height: size, '--k2-ch-cut': `${chamferCutFor(size)}px`, '--k2-ch-bw': '0px' } as CSSProperties}
            data-channel-glyph-box=""
          >
            <HomeChatChannelGlyph inviteOnly={inviteOnly} size={Math.round((size * 26) / BASE_PICTURE)} />
            <span className="dsl-rim" aria-hidden />
          </span>
        )
      }
    />
  )
}

/** A Grok Bot: its picture and name; it opens its chat (as its row: never
 *  from the web page for another server's), its row's menu (move to a
 *  group, remove), and another server's pill. */
function GrokTile({ home, row, box, hereChip }: { home: Home; row: HomeRow; box: TileBox; hereChip: string | null }): React.JSX.Element {
  const hostKey = parseHomeAddress(row.address)?.host ?? ''
  const agentId = grokBotIdFromAddress(row.address) ?? ''
  const selected = useHomeRowOnScreen(row, null)
  const avatarUrl = useHomeRowAvatar(row.address)
  const color = useHomeRowColor(row.address) ?? OTHER_SERVER_AVATAR_COLOR
  const connectedKey = useConnectHostStore((s) => activeHomeHostKey(s.activeHost))
  const hosts = useConnectHostStore((s) => s.hosts)
  const onConnected = hostKey === connectedKey
  const remoteOnWeb = isWebClient() && !onConnected
  return (
    <TileView
      id={row.address}
      name={row.label}
      {...box}
      named
      mark={null}
      unread={null}
      needsYou={false}
      selected={selected}
      dimmed={remoteOnWeb}
      server={onConnected ? hereChip : serverLabelFor(hostKey, hosts)}
      color={color}
      action={remoteOnWeb ? 'Open this Grok Bot from the desktop app' : null}
      attrs={{ 'data-home-tile': row.address, 'data-home-tile-grok': '' }}
      onOpen={() => {
        if (!remoteOnWeb && agentId) useGrokBotsStore.getState().openChat({ hostKey, agentId })
      }}
      onContextMenu={(e) => {
        e.preventDefault()
        void showContextMenu([moveToGroupItem(useHomesStore.getState().homes, home, row), { id: 'home-remove', label: removeFromGroupLabel(home.name) }]).then((clicked) => {
          if (runMoveToGroup(clicked, home, row)) return
          if (clicked === 'home-remove') useHomesStore.getState().removeRow(home.id, row.address)
        })
      }}
      avatar={
        <ProjectAvatar projectPath={`home:${row.address}`} projectName={row.label} projectColor={color} iconUrl={avatarUrl} size={box.m.picture} letterScale={TILE_LETTER_SCALE} fetchIcon={false} tile />
      }
    />
  )
}

/** A neighbouring group's tile, cheap (drawn beside a swipe): the picture
 *  and the name, no status, badges or effects. */
const noop = (): void => undefined
function ShellTile({ row, box }: { row: HomeRow; box: TileBox }): React.JSX.Element {
  const ws = useHereWorkspace(row)
  const avatarUrl = useHomeRowAvatar(row.address)
  const rowColor = useHomeRowColor(row.address)
  const chat = isHomeChatRow(row)
  const color = ws?.color ?? (chat ? 'var(--color-text-muted)' : (rowColor ?? OTHER_SERVER_AVATAR_COLOR))
  const name = ws?.name ?? row.label
  const iconUrl = ws ? (ws.iconUrl ?? cachedProjectIcon(ws.path)?.dataUrl ?? null) : avatarUrl
  return (
    <TileView
      id={row.address}
      name={name}
      {...box}
      named
      mark={null}
      unread={null}
      needsYou={false}
      selected={false}
      attrs={{ 'data-home-tile-shell': row.address, tabIndex: '-1', 'aria-hidden': 'true' }}
      onOpen={noop}
      onContextMenu={noop}
      avatar={<ProjectAvatar projectPath={ws?.path ?? `home:${row.address}`} projectName={name} projectColor={color} iconUrl={iconUrl} size={box.m.picture} letterScale={TILE_LETTER_SCALE} fetchIcon={false} tile />}
    />
  )
}

// ── Open: the phone's Home grid ──────────────────────────────────────────

/** A Home's tile items as laid out (grid cells, then the rows after them),
 *  for a drag's reading-order gap. */
function homeItemBoxes(container: Element): ZoneItemBox[] {
  return Array.from(container.querySelectorAll('[data-home-row]')).map((el) => {
    const r = el.getBoundingClientRect()
    return { left: r.left, top: r.top, right: r.right, bottom: r.bottom, grid: el.hasAttribute('data-dsl-grid-cell') }
  })
}

/** The drag's reading-order gap over the grid and the rows. */
export function homeTileGapAt(container: Element, x: number, y: number): number {
  return readingOrderGap(homeItemBoxes(container), x, y)
}

/** Where a release lands while tiles show: a bar between two grid cells,
 *  the rows' line between rows (the Server view's open grid's marks). */
export function HomeTileDropMark({ reorder, listRef, count }: { reorder: RowDragReorder<'home'>; listRef: React.RefObject<HTMLDivElement | null>; count: number }): React.JSX.Element | null {
  const list = listRef.current
  if (!list || reorder.dropLineTop('home') === null) return null
  let gap = -1
  for (let g = 0; g <= count; g++) if (reorder.showsDropLineAt('home', g)) gap = g
  if (gap < 0) return null
  const origin = list.getBoundingClientRect()
  const mark = dropMarkAt(homeItemBoxes(list), gap, { left: origin.left, top: origin.top })
  if (!mark) return null
  if (mark.kind === 'h') return <RowDropLine top={mark.top} inset={NAV_ROW_TEXT_INSET} />
  return (
    <div className="dsl-root" aria-hidden="true">
      <div data-row-drop-line="" className="dsl-drop-v" style={{ left: mark.left - 1, top: mark.top, height: mark.height }} />
    </div>
  )
}

export interface HomeTileGridProps {
  home: Home
  rows: HomeRow[]
  /** Shells only (a neighbouring group beside a swipe). */
  preview?: boolean
  /** The live grid's cells, for the list's drag (index in `rows`). */
  cellProps?: (row: HomeRow, index: number) => React.HTMLAttributes<HTMLDivElement>
}

/** How many of a group's entries are tiles (the first nine, pins first). */
export function homeTileCount(rows: readonly HomeRow[]): number {
  return Math.min(TILE_COUNT, rows.length)
}

/** The first nine entries as tiles, under the list's captions (Pinned over
 *  the pins, Agents over the rest once there are pins or the group is most
 *  recent first). The sizes scale from the sidebar's width as the Server
 *  view's grid does. */
export function HomeTileGrid({ home, rows, preview = false, cellProps }: HomeTileGridProps): React.JSX.Element | null {
  const [ref, measured] = useWidth<HTMLDivElement>()
  const hereChip = useHereChip()
  const g = gridLayout(measured || 240)
  const box: TileBox = { m: tileMetrics(g.picture), width: g.tile, nameGap: g.nameGap, padY: g.padY }
  const tiles = rows.slice(0, homeTileCount(rows))
  const pins = tiles.filter(isPinned)
  const rest = tiles.slice(pins.length)
  const agentsCaption = pins.length > 0 || !!home.recentFirst
  const gridStyle: CSSProperties = { gridTemplateColumns: `repeat(${GRID_COLS}, ${g.tile}px)`, padding: `6px ${g.side}px 8px`, columnGap: g.colGap, rowGap: g.rowGap }
  const cells = (list: HomeRow[], from: number): React.JSX.Element => (
    <div className="grid" style={gridStyle} data-home-tile-grid="" role={preview ? undefined : 'group'} aria-label={preview ? undefined : home.name}>
      {list.map((row, i) => (
        <div
          key={row.address}
          className="flex justify-center"
          data-home-row={preview ? undefined : row.address}
          data-home-row-preview={preview ? row.address : undefined}
          data-dsl-grid-cell=""
          data-pinned={isPinned(row) ? '' : undefined}
          {...(cellProps ? cellProps(row, from + i) : {})}
        >
          {preview ? <ShellTile row={row} box={box} /> : <HomeRowTile home={home} row={row} box={box} hereChip={hereChip} />}
        </div>
      ))}
    </div>
  )
  return (
    <div
      ref={ref}
      className="dsl-root w-full"
      data-home-tiles=""
      data-dsl-metrics={JSON.stringify({ ...box.m, sidebarWidth: measured, cell: g.tile, colGap: g.colGap, side: g.side, gridRowGap: g.rowGap })}
    >
      {pins.length > 0 && <HomeRowCaption kind="pinned" />}
      {pins.length > 0 && cells(pins, 0)}
      {rest.length > 0 && agentsCaption && <HomeRowCaption kind="agents" recentFirst={!!home.recentFirst} />}
      {rest.length > 0 && cells(rest, pins.length)}
    </div>
  )
}

// ── Collapsed: one column ────────────────────────────────────────────────

/** The short rule under a group's pinned tiles (the rail's own). */
function RailPinRule(): React.JSX.Element {
  return <span aria-hidden="true" data-home-rail-pin-rule="" className="mx-auto h-px w-5 flex-shrink-0 bg-[var(--color-divider)]" />
}

/** A group's entries as one column of tiles the rail's width, the pins
 *  first under the short rule. `preview`: a neighbouring group, as shells. */
export const HomeRailTiles = memo(function HomeRailTiles({ home, rows, preview = false }: { home: Home; rows: HomeRow[]; preview?: boolean }): React.JSX.Element {
  const [ref, , measuredInner] = useWidth<HTMLDivElement>()
  const hereChip = useHereChip()
  const inner = measuredInner || 76
  const m = tileMetrics(railPicture(inner))
  const padY = 6
  const box: TileBox = { m, width: Math.max(0, inner - 8), nameGap: Math.max(3, Math.round((8 * m.picture) / BASE_PICTURE)), padY, rail: true }
  const gap = Math.max(0, m.rowGap - 2 * padY)
  const pinCount = rows.filter(isPinned).length
  return (
    <div
      ref={ref}
      className="dsl-root flex w-full flex-col items-center"
      style={{ gap, paddingTop: 4, paddingBottom: 8 }}
      data-home-rail-tiles={preview ? 'preview' : ''}
      data-tiles-rail=""
      data-dsl-metrics={JSON.stringify({ ...m, inner, column: box.width, tileGap: gap })}
    >
      {rows.map((row, i) => [
        <div key={row.address} data-home-rail-row={preview ? undefined : row.address} data-pinned={isPinned(row) ? '' : undefined}>
          {preview ? <ShellTile row={row} box={box} /> : <HomeRowTile home={home} row={row} box={box} hereChip={hereChip} />}
        </div>,
        pinCount > 0 && i === pinCount - 1 && i < rows.length - 1 ? <RailPinRule key="pin-rule" /> : null,
      ])}
    </div>
  )
})
