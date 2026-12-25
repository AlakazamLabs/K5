// Home M4 — remote rooms in Home's main area (prd-home-v1 R8/R9; MS24,
// MS45, MS55).
//
// Each open remote room mounts the SAME room components the Agents page
// mounts (the tab strip, panes, pinned Chat, Inbox, Thread, Browser, file
// tabs, terminals), under its own `RoomProvider`, wrapped in the failure
// gate for its server. Home M5: a room on a server with the layout revision
// check is usable (no bar of its own: the top bar shows its server, 0.43.2);
// an older server's room stays view only, with a one-line notice.
// Hot rooms stay mounted (shown or hidden); warm and
// cold rooms are not rendered (their grids close; `stores/home-rooms.ts`
// keeps or drops the tabs store). The window's server never changes.
//
// 0.43.2 (prd-home-seamless-0432 Z8): these rooms render outside the keyed
// App, through `HomeRoomsHost.tsx`'s portal, so a top-switcher change keeps
// them mounted. The Agents shell only holds the slot they appear in.

import { useEffect, useRef } from 'react'
import { useStore } from 'zustand'
import { RoomProvider } from '@/components/Room/RoomContext'
import { TerminalArea } from '@/components/Terminal/TerminalArea'
import { LeftPanelContent, RightPanelContent } from '@/components/Layout/WorkspaceDrawers'
import { PageLiveContext } from '@/contexts/TabVisibilityContext'
import { useRoomTier } from '@/lib/room-tiers'
import { homeRooms, useHomeRoomsStore, type HomeRoomAccess, type HomeRoomEntry } from '@/stores/home-rooms'
import { usePageViewStore } from '@/stores/page-view'
import { useZenShown } from '@/lib/zen/zen-view'
import { RoomFailureGate, roomFailureActions, useRoomFailure } from './RoomFailure'
import { hostPool } from '@/lib/host-pool-instance'
import type { PinnedRoom } from '@/stores/room'
import type { ServerScope } from '@/kessel/server-scope'
import { useRemoteWarmPing } from '@/lib/remote-warm-ping'
import { PRODUCT_NAME } from '@/lib/brand'
import { useTip } from '@/lib/tip'
import { serverLabelForKey } from '@/lib/home-switch'
import { Button } from '@/components/ui'

/** Keeps the shown room's connection to its server warm (no UI). */
function RoomWarmPing({ scope, shown }: { scope: ServerScope; shown: boolean }): null {
  useRemoteWarmPing(scope, shown)
  return null
}

/** What a room's access notice says (Home M5), and, for an older server,
 *  the label of its "Switch to {server}" button (0.43.2 Z5: with the old
 *  default this row would have switched the window and been usable). A
 *  usable room shows no notice: the top bar already names its server. */
export function roomAccessCopy(
  access: HomeRoomAccess | null,
  serverLabel: string,
  version: string | null = null,
): { chip: string; title: string; switchLabel: string | null } {
  if (access === 'use') {
    return {
      chip: 'Remote room',
      title: `Everything you do here happens on ${serverLabel}: typing, tabs, files and chats.`,
      switchLabel: null,
    }
  }
  if (access === 'view-older-server') {
    const runs = version === null ? `an older ${PRODUCT_NAME}` : `${PRODUCT_NAME} ${version}`
    return {
      chip: 'View only',
      title: `${serverLabel} runs ${runs}, which can’t save this room’s tabs safely.`,
      switchLabel: `Switch to ${serverLabel}`,
    }
  }
  return { chip: 'View only', title: 'Nothing is sent to that server from this room.', switchLabel: null }
}

/** 0.43.2: the old room bar ("Remote room", "{agent} on {server}", that
 *  server's people) is gone, because the top bar follows the focused room's
 *  server (label, people, usage, Keep awake). What stays is a one-line
 *  notice, only when the room is not usable: View only, why, and on an
 *  older server a "Switch to {server}" button. A usable room renders
 *  nothing here. Failures (offline, sign in, too old) are
 *  `RoomFailureGate`'s banners, around the room. */
export function RoomAccessNotice({
  room,
  access,
}: {
  room: PinnedRoom
  access: HomeRoomAccess | null
}): React.JSX.Element | null {
  const tip = useTip()
  const version = useStore(hostPool.store, (s) => s.entries[room.scope.hostKey]?.boot?.version ?? null)
  if (access === 'use') return null
  const copy = roomAccessCopy(access, room.scope.label, version)
  return (
    <div
      className="flex flex-shrink-0 items-center gap-2 border-b border-[var(--color-border)] px-3 py-1 text-[10px] text-[var(--color-text-muted)]"
      data-room-notice=""
      data-room-access={access ?? ''}
    >
      <span className="flex-shrink-0 text-[var(--color-text-secondary)]" data-room-chip="">
        {copy.chip}
      </span>
      <span className="truncate" data-room-note="">
        {copy.title}
      </span>
      {copy.switchLabel !== null && (
        <button
          type="button"
          className="flex-shrink-0 border border-[var(--color-border)] px-1.5 py-px text-[var(--color-text-secondary)] hover:bg-white/[0.05] no-drag cursor-pointer"
          data-room-switch=""
          title={tip(`Switch this window to ${room.scope.label} to type and change tabs`)}
          onClick={() => roomFailureActions(room.scope.hostKey).openServer()}
        >
          {copy.switchLabel}
        </button>
      )}
    </div>
  )
}

/** How often the shown room is checked for something on screen. */
const SHOWN_CHECK_MS = 250

/** What the room's tabs store says: how many tabs, and the tab on screen
 *  (its id and the kind of its active item), or null when it can't say. */
export interface RoomTabsView {
  count: number
  active: { tabId: string; kind: string } | null
}

/** What the room's view says while it is checked: something of it is on
 *  screen (`shown`), certainly nothing (`missing`: no pane for the active
 *  tab, or one without a size), or not sure (`uncertain`). */
export type RoomViewState = 'shown' | 'missing' | 'uncertain'

/** Is something of the room on screen?
 *  - Restored with no tabs: its empty state shows.
 *  - Tabs but none active: not sure (a tab may still be drawn).
 *  - The active tab's pane missing or without a size: certainly nothing.
 *  - A terminal, browser or file pane with a size: shown (they draw their own
 *    connecting and error states).
 *  - A chat (agent) pane with a size: shown once it draws a terminal, a frame
 *    or any text besides its tab bar; looking empty is only "not sure" (its
 *    chat may live in the Thread, or be on its way). */
export function roomViewState(el: Element | null, tabs: RoomTabsView | null): RoomViewState {
  if (!el || !tabs) return 'uncertain'
  if (tabs.count === 0) return 'shown'
  if (!tabs.active) return 'uncertain'
  const sized = (p: Element): boolean => {
    const r = (p as HTMLElement).getBoundingClientRect()
    return r.width > 0 && r.height > 0
  }
  // With Sessions in the Thread, the Chat tab may show another session's own
  // body (TabBodies: `data-sessions-swapped`): that body is what is on screen.
  const swapped = [...el.querySelectorAll('[data-sessions-swapped] [data-pane-group-id]')].find(sized)
  if (swapped) return paneContent(swapped)
  const pane = [...el.querySelectorAll('[data-pane-group-id]')].find((p) => p.getAttribute('data-tab-id') === tabs.active?.tabId)
  if (!pane || !sized(pane)) return 'missing'
  if (tabs.active.kind !== 'agent') return 'shown'
  return paneContent(pane)
}

/** A pane on screen that may hold nothing yet: shown once it draws a
 *  terminal, a frame or any text besides its tab bar; else not sure. */
function paneContent(pane: Element): RoomViewState {
  if (pane.querySelector('[data-terminal-container], canvas, iframe')) return 'shown'
  const bar = pane.querySelector('[data-pane-tab-bar]')
  const text = (pane.textContent ?? '').replace(bar?.textContent ?? '', '').trim()
  return text.length > 0 ? 'shown' : 'uncertain'
}

export function roomTabsView(room: Pick<PinnedRoom, 'tabs'>): RoomTabsView | null {
  try {
    const st = room.tabs?.getState?.()
    if (!st) return null
    const count = st.tabs.length + st.extraGroups.reduce((n, g) => n + g.tabs.length, 0)
    // The active tab may sit in a split column (an extra group).
    const all = [...st.tabs, ...st.extraGroups.flatMap((g) => g.tabs)]
    const extraActive = st.extraGroups.map((g) => g.activeTabId).find((id) => id !== null) ?? null
    const tab = all.find((t) => t.id === st.activeTabId) ?? (st.tabs.length === 0 ? all.find((t) => t.id === extraActive) : undefined)
    if (!tab) return { count, active: null }
    const leaf = typeof tab.mosaicTree === 'string' ? tab.mosaicTree : null
    const group = (leaf ? tab.paneGroups.get(leaf) : undefined) ?? [...tab.paneGroups.values()][0]
    const item = group?.items[group.activeItemIndex] ?? group?.items[0]
    return { count, active: { tabId: tab.id, kind: item?.type ?? 'unknown' } }
  } catch {
    return null
  }
}

/** While this row is the one on screen and nothing of it showed yet, look
 *  for it (homeRooms' "shown" watch: open is not enough). */
function useShownWatch(ref: React.RefObject<HTMLDivElement | null>, entry: HomeRoomEntry, shown: boolean): void {
  const room = entry.room
  const done = entry.shown === true && !entry.stalled && !entry.quiet
  useEffect(() => {
    // Until the saved tabs are restored there is nothing to look at (homeRooms
    // knows that on its own).
    if (!shown || done || !room || entry.tabsReady !== true) return
    const check = (): void => {
      const view = roomViewState(ref.current, roomTabsView(room))
      if (view === 'shown') homeRooms.markShown(entry.address)
      else homeRooms.noteView(entry.address, view)
    }
    check()
    const t = setInterval(check, SHOWN_CHECK_MS)
    return () => clearInterval(t)
  }, [ref, shown, done, room, entry.address, entry.tabsReady])
}

/** One remote room, mounted while hot. Hidden (not focused) unless shown. */
function PinnedRoomShell({ entry, shown }: { entry: HomeRoomEntry; shown: boolean }): React.JSX.Element | null {
  const room = entry.room
  const ref = useRef<HTMLDivElement | null>(null)
  useShownWatch(ref, entry, shown)
  // The server's own failure (sign in, offline) has the room: never cover it.
  const failure = useRoomFailure(room?.scope.hostKey ?? entry.hostKey)
  if (!room) return null
  return (
    <div
      ref={ref}
      className="relative h-full w-full flex-col"
      style={{ display: shown ? 'flex' : 'none' }}
      aria-hidden={shown ? undefined : true}
      data-home-room={entry.address}
      data-room-area=""
      onPointerDownCapture={() => homeRooms.input(entry.address)}
      onKeyDownCapture={() => homeRooms.input(entry.address)}
      onFocusCapture={() => homeRooms.focused(entry.address)}
    >
      <RoomWarmPing scope={room.scope} shown={shown} />
      <RoomProvider room={room} shown={shown}>
        <RoomFailureGate hostKey={room.scope.hostKey}>
          <div className="flex h-full min-h-0 w-full flex-col">
            <RoomAccessNotice room={room} access={entry.access} />
            <div className="min-h-0 flex-1">
              {/* `shown` already means "Home is the page and this is the
                  room on screen"; the window's own PageLive is about the
                  window's room, which is hidden now. */}
              <PageLiveContext.Provider value={shown}>
                <TerminalArea cwd={room.cwd()} />
              </PageLiveContext.Provider>
            </div>
          </div>
        </RoomFailureGate>
      </RoomProvider>
      {failure === null && entry.stalled && !entry.shown && <StalledRoom entry={entry} />}
      {failure === null && entry.quiet && !entry.stalled && !entry.shown && <QuietRoomBar entry={entry} />}
    </div>
  )
}

/** A room that is open but showed nothing in time: the failure view over it,
 *  until it shows (then this goes and the room is there). */
function StalledRoom({ entry }: { entry: HomeRoomEntry }): React.JSX.Element {
  return (
    <div
      className="absolute inset-0 z-10 flex items-center justify-center bg-[var(--color-bg)]"
      data-home-room-stalled=""
      data-toast-host="workspace"
    >
      <div className="text-center">
        <p className="text-xs text-[var(--color-text-muted)]">{`Couldn’t show ${entry.label}: its tabs didn’t load in time.`}</p>
        <Button variant="default" size="md" className={PENDING_BUTTON_CLASS} onClick={() => void homeRooms.retry(entry.address, { fromPerson: true })}>
          Retry
        </Button>
        <Button
          variant="default"
          size="md"
          className={`${PENDING_BUTTON_CLASS} ml-2`}
          data-room-stalled-switch=""
          onClick={() => roomFailureActions(entry.hostKey).openServer()}
        >
          Switch to {serverLabelForKey(entry.hostKey)}
        </Button>
      </div>
    </div>
  )
}

/** Not shown in time, but not certain (a pane is there and may just look
 *  empty): a slim bar at the room's top edge, never over the room, that
 *  goes by itself as soon as something shows. */
function QuietRoomBar({ entry }: { entry: HomeRoomEntry }): React.JSX.Element {
  return (
    <div
      className="absolute inset-x-0 top-0 z-10 flex items-center justify-center gap-2 border-b border-[var(--color-border)] bg-[var(--color-bg)] px-3 py-1.5"
      data-home-room-quiet=""
      role="status"
    >
      <span className="text-xs text-[var(--color-text-secondary)]">Nothing here yet?</span>
      <Button variant="default" size="sm" onClick={() => void homeRooms.retry(entry.address, { fromPerson: true })}>
        Retry
      </Button>
      <Button variant="default" size="sm" data-room-quiet-switch="" onClick={() => roomFailureActions(entry.hostKey).openServer()}>
        {`Switch to ${serverLabelForKey(entry.hostKey)}`}
      </Button>
    </div>
  )
}

/** Mounted only while the room is hot (MS24): unmounting closes its grids,
 *  overlays and chat socket; its workspace socket lives in the tabs store. */
function HotRoom({ entry, shown }: { entry: HomeRoomEntry; shown: boolean }): React.JSX.Element | null {
  const tier = useRoomTier(entry.room?.key ?? '')
  if (tier !== 'hot') return null
  return <PinnedRoomShell key={`${entry.address}#${entry.generation}`} entry={entry} shown={shown} />
}

/** The pending and stalled rows' buttons (Retry, Switch to): the shared
 *  Button, so each look gives them its shape (Terminal's cut corners, the
 *  focus ring along them) and its hover; only the spacing is theirs. */
const PENDING_BUTTON_CLASS = 'mt-2'

/** The shown row while it is not an open room yet (or could not open). */
function PendingRoom({ entry }: { entry: HomeRoomEntry }): React.JSX.Element {
  const failure = useRoomFailure(entry.hostKey)
  // The server came back (its failure, say a sign-in, just went away): try
  // the list again. Only on that change: an error with the server fine all
  // along is the store's own few tries (HOME_ROOM_AUTO_RETRY_MS), then the
  // person's Retry, never a loop. Not after a server that did not answer in
  // time (that would wait again): the person retries or switches to it.
  const hadFailure = useRef(failure !== null)
  useEffect(() => {
    const cameBack = hadFailure.current && failure === null
    hadFailure.current = failure !== null
    if (cameBack && entry.phase === 'error' && !entry.timedOut) void homeRooms.retry(entry.address)
  }, [entry.phase, entry.address, failure, entry.timedOut])
  const text =
    entry.phase === 'resolving'
      ? `Opening ${entry.label}…`
      : entry.phase === 'not-found'
        ? `${entry.label} is not on that server any more.`
        : `Couldn’t open ${entry.label}${entry.error ? `: ${entry.error}` : '.'}`
  return (
    <div className="h-full w-full" data-home-room={entry.address} data-home-room-phase={entry.phase}>
      <RoomFailureGate hostKey={entry.hostKey}>
        <div className="flex h-full w-full items-center justify-center" data-toast-host="workspace">
          <div className="text-center">
            <p className="text-xs text-[var(--color-text-muted)]">{text}</p>
            {entry.phase !== 'resolving' && (
              <Button variant="default" size="md" className={PENDING_BUTTON_CLASS} onClick={() => void homeRooms.retry(entry.address, { fromPerson: true })}>
                Retry
              </Button>
            )}
            {entry.phase === 'error' && entry.timedOut && (
              <Button
                variant="default"
                size="md"
                className={`${PENDING_BUTTON_CLASS} ml-2`}
                data-room-timeout-switch=""
                onClick={() => roomFailureActions(entry.hostKey).openServer()}
              >
                Switch to {serverLabelForKey(entry.hostKey)}
              </Button>
            )}
          </div>
        </div>
      </RoomFailureGate>
    </div>
  )
}

/** Every remote room this window holds, for Home's main area. Rendered by
 *  `HomeRoomsPortal` (outside the keyed App), shown in the shell's slot. */
export function HomeRemoteRooms(): React.JSX.Element {
  const zenShown = useZenShown()
  const entries = useHomeRoomsStore((s) => s.entries)
  const shown = useHomeRoomsStore((s) => s.shown)
  // prd-zen-mode-v1 Z7/Z48: while Zen owns the window, Home's rooms are
  // not on screen: no room is `shown`, so PageLive is false and their grids
  // park. Their keep-alive and workspace sockets stay (Zen's conversations
  // use them).
  const onHome = usePageViewStore((s) => s.page === 'home') && !zenShown
  // Home's page visibility (the tier clock) is driven by the portal host,
  // which also knows when the rooms are parked.
  const shownEntry = shown ? entries[shown] : undefined
  return (
    <>
      {Object.values(entries).map((entry) =>
        entry.phase === 'open' ? (
          <HotRoom key={entry.address} entry={entry} shown={onHome && shown === entry.address} />
        ) : null,
      )}
      {onHome && shownEntry && shownEntry.phase !== 'open' && <PendingRoom key={shownEntry.address} entry={shownEntry} />}
    </>
  )
}

/** The shown remote room (on Home), or null. */
export function useShownRemoteRoom(): { entry: HomeRoomEntry; room: PinnedRoom | null } | null {
  const onHome = usePageViewStore((s) => s.page === 'home')
  const entry = useHomeRoomsStore((s) => (s.shown ? s.entries[s.shown] : undefined))
  if (!onHome || !entry) return null
  return { entry, room: entry.phase === 'open' ? entry.room : null }
}

/** The shown remote room's drawers: the same drawer components, in that
 *  room (its files, chat history, Workspace panel). */
export function RemoteRoomDrawer({ room, side }: { room: PinnedRoom; side: 'left' | 'right' }): React.JSX.Element {
  return (
    <RoomProvider room={room}>
      <div className="contents" data-room-key={room.key}>
        {side === 'left' ? <LeftPanelContent rootPath={room.cwd()} /> : <RightPanelContent rootPath={room.cwd()} />}
      </div>
    </RoomProvider>
  )
}
