// Home M4 — remote rooms on Home (prd-home-multi-server-client MS24, MS39,
// MS40, MS45, MS55; prd-home-v1 R6–R9, R11).
//
// With "Open other servers' agents in Home" on (the default on macOS and
// Linux from 0.43.2), a Home row on another server opens THAT server's room
// in Home's main area. The window's server does not change.
// The room is the same components the Agents page mounts (R8/R9), bound to
// a pinned room (`createPinnedRoom`) on the row's server.
//
// Home M5: the room is USABLE (typing, tabs, closes, splits, files, chat
// history, heartbeats — all on its server, through the room allowlist) when
// its server has the layout revision check (`with_revision`, the P0 daemon
// half): the room then saves B's layout with `baseRevision` and merges on a
// 409. An older server keeps M4's view-only room, with a note saying why
// (MS43, plan decision 7). The probe reads B's layout once per build.
//
// This store owns, per window:
//   - the pinned rooms Home has opened, keyed by Home row address;
//   - which one is on screen (`shown`; null = the window's own room);
//   - their tiers (`lib/room-tiers.ts`): hot rooms stay mounted (shown or
//     hidden), so their grids, overlays and workspace socket stay open; a
//     warm room is unmounted (grids close) but keeps its tabs store and its
//     ONE workspace socket (presence on B, tab strip freshness); a cold room
//     is disposed (no sockets) and forgotten — showing it again rebuilds it;
//   - its keep-alive (`lib/room-keep-alive.ts`): `projects/activate` on B
//     through the pool on open, on focus, after an idle hour, and hourly
//     while hot (MS39).
//
// A top-switcher change (prd-home-seamless-0432 Z6/Z7, superseding Q1)
// keeps every pinned room on a server other than the switch's destination:
// its tabs store, workspace socket and carrier, server view, heartbeats,
// keep-alive, tier and `shown`. Only the destination's rooms close (a row
// on the window's server is the window's own room, MS13), and a shown one
// is promoted: the primary room selects the same workspace once the
// destination's list lands. The compare is on Home host keys, so a session
// mint or an id-only re-key of the window's server closes nothing.

import { create, type StoreApi, type UseBoundStore } from 'zustand'
import { scopeForHost, type ServerScope } from '@/kessel/server-scope'
import { createPinnedRoom, type PinnedRoom, type PinnedRoomInput, type RoomProjectsStore } from '@/stores/room'
import { roomTiers, type RoomTierChange, type RoomTierManager } from '@/lib/room-tiers'
import { createRoomKeepAlive, type RoomKeepAlive } from '@/lib/room-keep-alive'
import { hostPool } from '@/lib/host-pool-instance'
import { fetchServerProjects, primaryWorkspaceOf } from '@/lib/server-projects'
import { activeHomeHostKey, findWorkspaceForRow, homeAddress } from '@/lib/home-address'
import { homeAvatarSync } from '@/lib/home-avatars'
import { requestHostSelect } from '@/lib/home-pending-select'
import { homeRoomVerdict, oldServerToastText } from '@/lib/home-room-floor'
import { roomFailure, type RoomFailureKind } from '@/lib/room-failure'
import { serverLabelForKey, switchWindowToRow, toastOldServerOnce } from '@/lib/home-switch'
import { createStore } from 'zustand/vanilla'
import type { HomeRow } from '@/stores/homes'
import { onActiveHostChange, useConnectHostStore } from '@/stores/connect-host'
import type { HostPool, KeepAliveResult } from '@/lib/host-pool'
import type { ProjectWithWorkspaces } from '@/stores/projects'
import { daemonCliGet } from '@/lib/daemon-cli'
import { onAgentIdentityChanged, onProjectsChanged, type AgentIdentityChangedEvent } from '@/stores/session-events'
import { agentIdentityNeedsRefetch, applyAgentIdentity } from '@/lib/agent-identity'
import { repairHomeRowsFromList, useHomesStore } from '@/stores/homes'

export type HomeRoomPhase =
  /** Reading that server's project list. */
  | 'resolving'
  /** The room exists (its tier says how connected it is). */
  | 'open'
  /** The row's agent is not on that server any more. */
  | 'not-found'
  /** The list could not be read (the failure gate shows why). */
  | 'error'
  /** Only ever RETURNED by `open` / `retry`, never stored: the server turned
   *  out to be below the floor once the pool knew its version (Z42). The
   *  entry is gone; the row switched the window if it was on screen. */
  | 'switched'

/** Home M5: what the user can do in an open room. */
export type HomeRoomAccess =
  /** Type, open / close / split tabs, write files … on that server. */
  | 'use'
  /** That server has no layout revision check (an older K2): view only
   *  until it updates (MS43). */
  | 'view-older-server'

/** How long a Home room may stay "Opening…" before it shows the failure
 *  (Retry, switch to that server). A slow server's answer still opens it. */
export const HOME_ROOM_OPEN_TIMEOUT_MS = 12_000

/** An open that failed (an error, not a time out) tries again by itself
 *  after these pauses, and at once when the server's state changes, all
 *  inside the same HOME_ROOM_OPEN_TIMEOUT_MS from the click. */
export const HOME_ROOM_AUTO_RETRY_MS: readonly number[] = [500, 1500, 4000]

/** Never two of those tries closer than this. */
export const HOME_ROOM_RETRY_GAP_MS = 250

export interface HomeRoomEntry {
  /** The Home row address (`handle::host`). */
  address: string
  hostKey: string
  label: string
  phase: HomeRoomPhase
  error: string | null
  room: PinnedRoom | null
  /** Home M5: null until the room is open. */
  access: HomeRoomAccess | null
  /** Bumped on every (re)build, so React remounts a rebuilt room. */
  generation: number
  /** The error is a server that did not answer in time
   *  (HOME_ROOM_OPEN_TIMEOUT_MS): no automatic retry, the person picks. */
  timedOut?: boolean
  /** The room's saved tabs are restored (`room.tabs.room.open()` resolved). */
  tabsReady?: boolean
  /** Something of the room is on screen: a tab's pane, or its empty state
   *  when it has no tabs (`markShown`, from HomeRemoteRooms). */
  shown?: boolean
  /** Open, on screen as the shown row, but nothing of it shown after
   *  HOME_ROOM_OPEN_TIMEOUT_MS: the failure view covers it until it shows. */
  stalled?: boolean
  /** What the room's view last said while not shown: certain that nothing
   *  of it is there (`missing`: no pane for the active tab, or one without
   *  a size), or not sure (`uncertain`: a pane is there but looks empty). */
  view?: 'missing' | 'uncertain'
  /** Not shown in time, but not certain: a slim bar asks "Nothing here
   *  yet?" at the room's edge; it never covers the room. */
  quiet?: boolean
}

interface HomeRoomsState {
  entries: Record<string, HomeRoomEntry>
  /** The row address on screen, or null (the window's own room). */
  shown: string | null
}

export interface HomeRoomsDeps {
  tiers: RoomTierManager
  /** Build the pinned room (tests pass a fake). */
  createRoom(input: PinnedRoomInput): PinnedRoom
  listProjects(scope: ServerScope): Promise<ProjectWithWorkspaces[]>
  /** Make sure the pool knows that server's version before the room is
   *  built: the room's feature gates (`scope.serverSupports`, e.g. B's
   *  tab-order broadcasts) are decided when its socket opens. */
  knowServer(hostKey: string): Promise<void>
  keepAlive(hostKey: string, projectId: string): Promise<KeepAliveResult>
  scopeFor(hostKey: string): ServerScope
  /** Home M5 (MS43): does that server answer the layout read with its
   *  revision (`with_revision`)? Only then may the room save B's layout. */
  layoutRevisionSupported(scope: ServerScope, projectId: string, workspaceId: string): Promise<boolean>
  /** Home M5: that server's `projects_changed` (a worktree created or closed
   *  in the room), so the room's project list follows its server. */
  onProjectsChanged(scope: ServerScope, fn: () => void): () => void
  /** Agent rename live update: that server's `agent_identity_changed`, so
   *  the room's list (and its Home row label) follows a rename made by
   *  anyone. Optional: absent, the room still follows `projects_changed`. */
  onAgentIdentityChanged?(scope: ServerScope, fn: (e: AgentIdentityChangedEvent) => void): () => void
  /** The agent `handle` on `hostKey` has a new picture (an
   *  `agent_identity_changed` naming `image`, or a field this client can't
   *  patch): refetch that Home row's cached avatar. Optional. */
  avatarChanged?(hostKey: string, handle: string): void
  /** Rename repair of the Home rows on `hostKey` from that server's fresh
   *  list (labels follow names, row colors follow agent colors). Optional. */
  repairRows?(hostKey: string, projects: ProjectWithWorkspaces[]): void
  /** Z5/Z42: the server's version once `knowServer` resolved: null while
   *  the pool has not read its `/boot-status` (the room goes on and fails
   *  on its own), else whether it is below the floor and its version. */
  floorCheck(hostKey: string): { belowFloor: boolean; version: string | null } | null
  /** Z5/Z42: a room's server is below the floor. Switch the window to the
   *  row's server (only when `switchWindow`: the room was on screen) and
   *  say why once per server. */
  belowFloor(row: HomeRow, hostKey: string, version: string | null, switchWindow: boolean): void
  /** Z7/Z29: the window just switched to the shown room's server. Ask the
   *  primary room to select that row's workspace once the new server's
   *  list lands (`requestHostSelect`, keyed by the switcher id). Called
   *  synchronously inside the host-change subscriber pass. */
  promote(row: HomeRow): void
  now(): number
  /** The server's name for the person (its saved label). Default: the host key. */
  serverLabel?(hostKey: string): string
  /** Why a server below the floor can't open a room here (the Z5 words). */
  belowFloorText?(hostKey: string, version: string | null): string
  /** That server's state in the connection pool changed (reach, sign-in,
   *  version): an open that failed tries again at once. Returns the unsub. */
  onServerChange?(hostKey: string, fn: () => void): () => void
  /** Has that server really said no (a revoked or needed sign-in, a new
   *  password, removed, no access, too old)? Then an open that failed stops
   *  trying at once and the room's failure view says why. Offline,
   *  restarting, connecting and signing in are not a no: those try again. */
  serverRefused?(hostKey: string): boolean
  /** A room opened on a server the pool says needs a sign-in, and its
   *  first read was refused: sign in ONCE now with the saved password
   *  (never when the server refused that password before, nor without
   *  one). Every open shows its room; `fromPerson` says whether a person
   *  asked (a click, a shortcut, a link, Retry) or Home showed the agent by
   *  itself after a load (home-auto-select, open() without it): the pool
   *  limits each its own way (host-login-coord, OpenSignInKind). There is
   *  no hidden or warm open through open().
   *  'landed': signed in, or already fine; 'waiting': another window is
   *  signing in, the open goes on when the server's state changes. */
  signInForOpen?(hostKey: string, opts: { fromPerson: boolean }): Promise<'landed' | 'waiting' | 'no'>
  /** That server's state as far as an open cares (reach, login, version),
   *  as one comparable word; a change to it is worth a try. */
  serverState?(hostKey: string): string
  /** One-shot timer (tests pass a fake clock). Default: setTimeout. */
  setTimer?(fn: () => void, ms: number): unknown
  clearTimer?(handle: unknown): void
  setInterval(fn: () => void, ms: number): unknown
  clearInterval(handle: unknown): void
}

export interface HomeRooms {
  readonly store: UseBoundStore<StoreApi<HomeRoomsState>>
  /** Open (or show again) the row's room on `hostKey`. Resolves when the
   *  room's layout is loaded, or the row resolved to not-found / error. */
  open(row: HomeRow, hostKey: string, opts?: { fromPerson?: boolean }): Promise<HomeRoomEntry>
  /** Show the window's own room (a local row, or leaving a remote row). */
  showPrimary(): void
  /** The room was focused (pointer or keyboard inside it). */
  focused(address: string): void
  /** Input in the room (sends the keep-alive after an idle hour). */
  input(address: string): void
  /** Close one room now (dispose, forget). */
  close(address: string): Promise<void>
  /** Close every room (tests). */
  closeAll(): Promise<void>
  /** Z7: the window's server changed from `prevHomeKey` to `nextHomeKey`
   *  (Home host keys). Same key: nothing. Otherwise only the rooms on
   *  `nextHomeKey` close (the shown one is promoted first); every other
   *  room is kept as it is. Resolves when those rooms are disposed. */
  onWindowHostChanged(prevHomeKey: string, nextHomeKey: string): Promise<void>
  /** That server's session ended for the person it was (a sign-out, an
   *  expiry, another person's login): its rooms close now, with everything
   *  they read for that person, and save nothing on the way (the login now
   *  may be somebody else's). The one on screen goes too: Home shows this
   *  window's own until the person opens a row again. */
  onSessionEnded(hostKey: string): Promise<void>
  /** Retry a room that failed to resolve, or one open but stalled (built
   *  again from the start). */
  retry(address: string, opts?: { fromPerson?: boolean }): Promise<HomeRoomEntry | null>
  /** The room's view has something on screen (a pane, or its empty state). */
  markShown(address: string): void
  /** The room's view while not shown yet: `missing` (certain) or `uncertain`. */
  noteView(address: string, view: 'missing' | 'uncertain'): void
  /** Home itself left / came back on screen (another page, Settings): the
   *  shown room's off-screen clock starts / stops. */
  setPageVisible(visible: boolean): void
}

export function createHomeRooms(deps: HomeRoomsDeps): HomeRooms {
  const store = create<HomeRoomsState>(() => ({ entries: {}, shown: null }))
  const keepAlives = new Map<string, RoomKeepAlive>()
  const projectSubs = new Map<string, () => void>()
  const rows = new Map<string, HomeRow>()
  let generation = 0
  /** Is Home on screen? A shown room is only visible (hot, focused) then. */
  let pageVisible = true

  const patch = (address: string, next: Partial<HomeRoomEntry>): HomeRoomEntry => {
    const prev = store.getState().entries[address]
    if (!prev) throw new Error(`home rooms: no entry for ${address}`)
    const entry = { ...prev, ...next }
    store.setState((s) => ({ entries: { ...s.entries, [address]: entry } }))
    return entry
  }

  const addressForRoomKey = (roomKey: string): string | null => {
    for (const e of Object.values(store.getState().entries)) {
      if (e.room?.key === roomKey) return e.address
    }
    return null
  }

  /** Dispose a room and forget its entry (the entry goes at once, before
   *  the room is disposed). */
  const teardown = async (address: string, opts?: { save?: boolean }): Promise<void> => {
    const entry = store.getState().entries[address]
    if (!entry) return
    stopWatch(address)
    stopAutoRetry(address)
    opens.delete(address)
    const ka = keepAlives.get(address)
    keepAlives.delete(address)
    ka?.dispose()
    projectSubs.get(address)?.()
    projectSubs.delete(address)
    store.setState((s) => {
      const entries = { ...s.entries }
      delete entries[address]
      return { entries, shown: s.shown === address ? null : s.shown }
    })
    if (entry.room) {
      deps.tiers.close(entry.room.key)
      await entry.room.dispose(opts)
    }
  }

  deps.tiers.onTierChange((change: RoomTierChange) => {
    const address = addressForRoomKey(change.roomKey)
    if (!address) return
    const ka = keepAlives.get(address)
    if (change.to === 'cold') {
      void teardown(address)
      return
    }
    ka?.setHot(change.to === 'hot')
  })

  /** The newest build of each row: only its answers change the entry, so a
   *  Retry never waits behind a request that hangs. */
  const builds = new Map<string, number>()
  let buildSeq = 0
  const setTimer = deps.setTimer ?? ((fn: () => void, ms: number): unknown => setTimeout(fn, ms))
  const clearTimer = deps.clearTimer ?? ((h: unknown): void => clearTimeout(h as ReturnType<typeof setTimeout>))

  /** The "shown" watch of the row on screen: open is not enough, a pane (or
   *  the empty state of a room with no tabs) has to appear. Runs only while
   *  the row is the shown one; showing it again starts it afresh. */
  const watches = new Map<string, unknown>()
  const stopWatch = (address: string): void => {
    const t = watches.get(address)
    if (t === undefined) return
    clearTimer(t)
    watches.delete(address)
  }
  const startWatch = (address: string): void => {
    stopWatch(address)
    if (store.getState().entries[address]?.shown) return
    watches.set(
      address,
      setTimer(() => {
        watches.delete(address)
        const s = store.getState()
        const e = s.entries[address]
        if (!e || s.shown !== address || e.shown || e.phase !== 'open' || e.stalled || e.quiet) return
        // Covered only when certain: the tabs never restored, or the view
        // says the active tab has no pane on screen. Otherwise the slim bar.
        const certain = !e.tabsReady || e.view === 'missing'
        console.warn(
          `[home-rooms] ${address} open but nothing shown after ${Math.round(HOME_ROOM_OPEN_TIMEOUT_MS / 1000)} s (tabs ${e.tabsReady ? 'loaded' : 'not loaded'}, view ${e.view ?? 'unknown'})`,
        )
        patch(address, certain ? { stalled: true, quiet: false } : { quiet: true, stalled: false })
      }, HOME_ROOM_OPEN_TIMEOUT_MS),
    )
  }

  /** A room that has not opened after HOME_ROOM_OPEN_TIMEOUT_MS shows the
   *  failure (Retry, switch to that server) instead of "Opening…" for good;
   *  its build goes on, and still opens the room if the answer comes. */
  /** One open's tries: the deadline from the click (or the person's Retry),
   *  how many timed tries so far, the pending ones, when the last try began
   *  and the server's state (reach, login, version) when it last failed. */
  interface OpenTries {
    deadline: number
    tries: number
    timer: unknown | null
    changeTimer: unknown | null
    unsub: (() => void) | null
    lastTryAt: number
    lastState: string | null
    /** This open already signed in once (signInForOpen). */
    signedIn: boolean
    /** A person asked for this open (or for it again). */
    fromPerson: boolean
  }
  const opens = new Map<string, OpenTries>()
  const stopAutoRetry = (address: string): void => {
    const o = opens.get(address)
    if (!o) return
    if (o.timer !== null) clearTimer(o.timer)
    if (o.changeTimer !== null) clearTimer(o.changeTimer)
    o.unsub?.()
    o.timer = null
    o.changeTimer = null
    o.unsub = null
  }
  const startOpen = (address: string, fromPerson: boolean): void => {
    stopAutoRetry(address)
    opens.set(address, {
      deadline: deps.now() + HOME_ROOM_OPEN_TIMEOUT_MS,
      tries: 0,
      timer: null,
      changeTimer: null,
      unsub: null,
      lastTryAt: deps.now(),
      lastState: null,
      signedIn: false,
      fromPerson,
    })
  }

  /** The build ended in an error (not a time out). A build only READS
   *  (the pool's check, the project list, the layout probe): nothing is
   *  written twice. Until the one limit from the click, "Opening…" stays and
   *  it tries again:
   *    - after HOME_ROOM_AUTO_RETRY_MS (three timed tries), and
   *    - when that server's state (reach, login or version) differs from
   *      when it last failed: a server that was offline answers again, a
   *      login renewal ends. These don't count against the three (a renewal
   *      moves through several states in a moment); the limit ends them.
   *  Never two tries closer than HOME_ROOM_RETRY_GAP_MS. Never once the
   *  server has really said no (serverRefused: a revoked login …): the error
   *  stands at once, the room's failure view (sign in …) covers it, and
   *  PendingRoom tries again when that failure is gone. At the limit the
   *  error stands. False: no tries (the error stands now). */
  const autoRetry = (address: string, hostKey: string, error: string | null): boolean => {
    const o = opens.get(address)
    if (!o) return false
    const left = o.deadline - deps.now()
    const refused = deps.serverRefused?.(hostKey) === true
    // Refused only for want of a sign-in the saved password can still make
    // (the pool's automatic logins may be spent for minutes): the open signs
    // in once, now; the room opens without the error.
    const signIn = refused && !o.signedIn && !!deps.signInForOpen && left > HOME_ROOM_RETRY_GAP_MS
    if (refused && !signIn) return false
    if (left <= HOME_ROOM_RETRY_GAP_MS) return false
    const pause = o.tries < HOME_ROOM_AUTO_RETRY_MS.length ? HOME_ROOM_AUTO_RETRY_MS[o.tries] : null
    const timed = pause !== null && pause < left
    if (!signIn && !timed && !deps.onServerChange) return false
    console.warn(
      `[home-rooms] ${address} open failed (${error ?? 'no reason'}); ${signIn ? 'signing in with the saved password' : `trying again${timed ? ` in ${pause} ms` : ''} or when the server’s state changes`}`,
    )
    patch(address, { phase: 'resolving', error: null, timedOut: false })
    o.lastState = deps.serverState?.(hostKey) ?? null
    const stand = (): void => {
      // A later open (Retry, close and open again) owns the entry now.
      if (opens.get(address) !== o) return
      stopAutoRetry(address)
      if (store.getState().entries[address]?.phase === 'resolving') patch(address, { phase: 'error', error })
    }
    const tryNow = (countsAsTry: boolean): void => {
      stopAutoRetry(address)
      const e = store.getState().entries[address]
      if (!e || e.phase !== 'resolving' || opens.get(address) !== o) return
      if (deps.now() >= o.deadline || deps.serverRefused?.(hostKey)) {
        // Out of time, or the server has said no meanwhile (its view shows
        // at once): the error stands, nothing more is sent.
        patch(address, { phase: 'error', error })
        return
      }
      if (countsAsTry) o.tries += 1
      o.lastTryAt = deps.now()
      void build(address)
    }
    let signingIn = false
    if (signIn && deps.signInForOpen) {
      o.signedIn = true
      signingIn = true
      deps.signInForOpen(hostKey, { fromPerson: o.fromPerson }).then(
        (r) => {
          signingIn = false
          if (r === 'landed') tryNow(false)
          else if (r === 'no') stand()
          // 'waiting': another window's login; its outcome is a change.
        },
        () => stand(),
      )
    }
    o.timer = timed && !signIn ? setTimer(() => tryNow(true), pause) : setTimer(stand, left)
    o.unsub =
      deps.onServerChange?.(hostKey, () => {
        // Our own login moves the state as it goes: its outcome decides.
        if (signingIn) return
        if (deps.serverRefused?.(hostKey)) return stand()
        if (o.changeTimer !== null) return
        const state = deps.serverState?.(hostKey) ?? null
        if (state !== null && state === o.lastState) return
        const wait = o.lastTryAt + HOME_ROOM_RETRY_GAP_MS - deps.now()
        if (wait <= 0) return tryNow(false)
        o.changeTimer = setTimer(() => {
          o.changeTimer = null
          tryNow(false)
        }, wait)
      }) ?? null
    return true
  }

  const build = async (address: string): Promise<HomeRoomEntry> => {
    const id = ++buildSeq
    builds.set(address, id)
    const progress = { step: 'server' }
    // The whole open (with its automatic tries) has one limit from the click.
    const deadline = opens.get(address)?.deadline ?? deps.now() + HOME_ROOM_OPEN_TIMEOUT_MS
    const timer = setTimer(() => {
      const e = store.getState().entries[address]
      if (builds.get(address) !== id || e?.phase !== 'resolving') return
      stopAutoRetry(address)
      console.warn(`[home-rooms] ${address} no answer after ${Math.round(HOME_ROOM_OPEN_TIMEOUT_MS / 1000)} s at ${progress.step}`)
      patch(address, { phase: 'error', timedOut: true, error: `${deps.serverLabel?.(e.hostKey) ?? e.hostKey} didn’t answer in time.` })
    }, Math.max(0, deadline - deps.now()))
    try {
      const result = await buildSteps(address, () => builds.get(address) === id && !!store.getState().entries[address], progress)
      if (builds.get(address) === id && result.phase === 'error' && !result.timedOut && store.getState().entries[address]?.phase === 'error') {
        if (autoRetry(address, result.hostKey, result.error)) return store.getState().entries[address] ?? result
      }
      return result
    } finally {
      clearTimer(timer)
    }
  }

  const buildSteps = async (address: string, current: () => boolean, progress: { step: string }): Promise<HomeRoomEntry> => {
    const row = rows.get(address)
    if (!row) throw new Error(`home rooms: no row for ${address}`)
    const entry = store.getState().entries[address]
    if (!entry) throw new Error(`home rooms: no entry for ${address}`)
    const scope = deps.scopeFor(entry.hostKey)
    let projects: ProjectWithWorkspaces[]
    try {
      await deps.knowServer(entry.hostKey)
      if (!current()) return entry
      progress.step = 'list'
      // Z42: a row opened before the pool knew this server's version. Below
      // the floor, the room gives way to today's switch (Z5).
      const floor = deps.floorCheck(entry.hostKey)
      if (floor?.belowFloor && store.getState().entries[address]?.timedOut) {
        // A late answer after the row already showed it did not answer in
        // time: the person may be elsewhere now. Never switch the window on
        // its own; the failure says why and keeps Switch to.
        return patch(address, { phase: 'error', timedOut: true, error: deps.belowFloorText?.(entry.hostKey, floor.version) ?? null })
      }
      if (floor?.belowFloor) {
        const wasShown = store.getState().shown === address
        await teardown(address)
        deps.belowFloor(row, entry.hostKey, floor.version, wasShown)
        return { ...entry, phase: 'switched' }
      }
      projects = await deps.listProjects(scope)
    } catch (err) {
      if (!current()) return entry
      return patch(address, { phase: 'error', timedOut: false, error: err instanceof Error ? err.message : String(err) })
    }
    if (!current()) return entry
    const project = findWorkspaceForRow(projects, row)
    const ws = project ? primaryWorkspaceOf(project) : null
    if (!project || !ws) return patch(address, { phase: 'not-found', timedOut: false, error: null })

    let usable: boolean
    progress.step = 'layout'
    try {
      usable = await deps.layoutRevisionSupported(scope, project.id, ws.id)
    } catch (err) {
      if (!current()) return entry
      return patch(address, { phase: 'error', timedOut: false, error: err instanceof Error ? err.message : String(err) })
    }
    if (!current()) return entry
    const access: HomeRoomAccess = usable ? 'use' : 'view-older-server'

    const projectsStore = createStore<{ projects: ProjectWithWorkspaces[] }>(() => ({ projects }))
    projectSubs.get(address)?.()
    // Off once the room closes: a list still on its way then is for a room
    // (and maybe a login) that is gone, and repairs no row.
    let closed = false
    const refreshProjects = (): void => {
      deps.listProjects(scope).then(
        (next) => {
          if (closed) return
          projectsStore.setState({ projects: next })
          deps.repairRows?.(entry.hostKey, next)
        },
        (err) => console.warn(`[home-rooms] ${entry.hostKey} projects refresh failed:`, err),
      )
    }
    const offProjects = deps.onProjectsChanged(scope, refreshProjects)
    const offIdentity =
      deps.onAgentIdentityChanged?.(scope, (e) => {
        const prev = projectsStore.getState().projects
        const next = applyAgentIdentity(prev, e)
        if (next !== prev) {
          projectsStore.setState({ projects: next })
          deps.repairRows?.(entry.hostKey, next)
        }
        if (agentIdentityNeedsRefetch(e)) {
          refreshProjects()
          if (e.handle) deps.avatarChanged?.(entry.hostKey, e.handle)
        }
      }) ?? null
    projectSubs.set(address, () => {
      closed = true
      offProjects()
      offIdentity?.()
    })
    const room = deps.createRoom({
      scope,
      workspace: { projectId: project.id, workspaceId: ws.id, path: ws.worktreePath ?? project.path },
      projects: projectsStore as RoomProjectsStore,
      // MS39: the room's open/attach ⇒ activate goes to B through the pool.
      activateProject: (pid) => {
        void deps.keepAlive(entry.hostKey, pid)
      },
      readOnly: access !== 'use',
    })
    const ka = createRoomKeepAlive({
      hostKey: entry.hostKey,
      projectId: project.id,
      keepAlive: deps.keepAlive,
      now: deps.now,
      setInterval: deps.setInterval,
      clearInterval: deps.clearInterval,
    })
    keepAlives.set(address, ka)
    generation += 1
    const opened = patch(address, { phase: 'open', timedOut: false, error: null, room, access, generation })
    // Open now (maybe after the first limit): the shown watch starts afresh.
    if (store.getState().shown === address && pageVisible) startWatch(address)
    // Register with the tier manager either way; a room the user already
    // moved away from starts its off-screen clock right away.
    deps.tiers.show(room.key)
    if (!(store.getState().shown === address && pageVisible)) deps.tiers.hide(room.key)
    ka.setHot(deps.tiers.tier(room.key) === 'hot')
    await room.tabs.room.open()
    // Closed meanwhile (its session ended, or it was closed and opened
    // again): this room is disposed and nothing more is done with it.
    if (!current() || store.getState().entries[address]?.room !== room) return opened
    patch(address, { tabsReady: true })
    // The room's pinned Chat and Inbox tabs, as the window's own room gets
    // them after a workspace restore (R3). Agent names come from the room's
    // server (`agents/list`). A usable room saves them like B's own window
    // does (with the revision check); a view-only room saves nothing.
    room.tabs.room.ensurePinnedAgentTabForMode(project.agentMode ?? 'off', project.path)
    void ka.opened()
    return opened
  }

  const api: HomeRooms = {
    store,
    async open(row, hostKey, opts) {
      const fromPerson = opts?.fromPerson === true
      const address = row.address
      rows.set(address, row)
      const prevShown = store.getState().shown
      const prevRoom = prevShown && prevShown !== address ? store.getState().entries[prevShown]?.room : null
      if (prevRoom) deps.tiers.hide(prevRoom.key)
      if (prevShown && prevShown !== address) stopWatch(prevShown)
      const existing = store.getState().entries[address]
      store.setState({ shown: address })
      if (pageVisible && existing?.phase === 'open' && !existing.shown && !existing.stalled && !existing.quiet) startWatch(address)
      if (existing?.phase === 'open' && existing.room) {
        if (pageVisible) deps.tiers.show(existing.room.key)
        void keepAlives.get(address)?.focused()
        return existing
      }
      if (existing?.phase === 'resolving') {
        // A person asks for an open Home began by itself: theirs now.
        const o = opens.get(address)
        if (o && fromPerson) o.fromPerson = true
        return existing
      }
      startOpen(address, fromPerson)
      store.setState((s) => ({
        entries: {
          ...s.entries,
          [address]: {
            address,
            hostKey,
            label: row.label,
            phase: 'resolving',
            error: null,
            room: null,
            access: null,
            generation: existing?.generation ?? 0,
          },
        },
      }))
      return build(address)
    },
    showPrimary() {
      const shown = store.getState().shown
      if (shown === null) return
      stopWatch(shown)
      const room = store.getState().entries[shown]?.room
      if (room) deps.tiers.hide(room.key)
      store.setState({ shown: null })
    },
    focused(address) {
      void keepAlives.get(address)?.focused()
    },
    input(address) {
      void keepAlives.get(address)?.input()
    },
    close: teardown,
    async closeAll() {
      const addresses = Object.keys(store.getState().entries)
      await Promise.all(addresses.map((a) => teardown(a)))
      store.setState({ shown: null })
    },
    async onWindowHostChanged(prevHomeKey, nextHomeKey) {
      if (prevHomeKey === nextHomeKey) return
      const { entries, shown } = store.getState()
      const onDestination = Object.values(entries).filter((e) => e.hostKey === nextHomeKey)
      if (onDestination.length === 0) return
      // Promote before anything async: the primary room's restore reads
      // the request when the destination's list lands (Z29).
      const shownEntry = shown ? entries[shown] : undefined
      if (shownEntry && shownEntry.hostKey === nextHomeKey) {
        const row = rows.get(shownEntry.address)
        if (row) deps.promote(row)
      }
      // Each room is disposed through its own scope (Z12): its based save
      // flushes to that server, then its sockets close.
      await Promise.all(onDestination.map((e) => teardown(e.address)))
    },
    async onSessionEnded(hostKey) {
      const onServer = Object.values(store.getState().entries).filter((e) => e.hostKey === hostKey)
      await Promise.all(onServer.map((e) => teardown(e.address, { save: false })))
    },
    setPageVisible(visible) {
      pageVisible = visible
      const shown = store.getState().shown
      // The shown watch pauses while Home is hidden (Settings, another
      // page) and starts afresh when it is back, so it never stalls unseen.
      if (shown) {
        if (visible) startWatch(shown)
        else stopWatch(shown)
      }
      const room = shown ? store.getState().entries[shown]?.room : null
      if (!room) return
      if (visible) deps.tiers.show(room.key)
      else deps.tiers.hide(room.key)
    },
    markShown(address) {
      stopWatch(address)
      const entry = store.getState().entries[address]
      if (!entry || entry.phase !== 'open' || (entry.shown && !entry.stalled && !entry.quiet)) return
      patch(address, { shown: true, stalled: false, quiet: false, view: undefined })
    },
    noteView(address, view) {
      const entry = store.getState().entries[address]
      if (!entry || entry.phase !== 'open' || entry.shown || entry.view === view) return
      // Once the limit has passed, the cover follows what is certain.
      if (entry.stalled && view === 'uncertain') patch(address, { view, stalled: false, quiet: true })
      else if (entry.quiet && view === 'missing') patch(address, { view, quiet: false, stalled: true })
      else patch(address, { view })
    },
    async retry(address, opts) {
      const entry = store.getState().entries[address]
      if (entry?.phase === 'open' && (entry.stalled || entry.quiet)) {
        // Open but nothing showed: build it again from the start.
        const row = rows.get(address)
        if (!row) return entry
        await teardown(address)
        // The person moved to another row meanwhile: don't pull it back.
        const now = store.getState().shown
        if (now !== null && now !== address) return null
        return api.open(row, entry.hostKey, opts)
      }
      if (!entry || entry.phase === 'open' || entry.phase === 'resolving') return entry ?? null
      startOpen(address, opts?.fromPerson === true)
      patch(address, { phase: 'resolving', timedOut: false, error: null })
      return build(address)
    },
  }
  return api
}

/** MS43: B answers `workspace-layouts/load?with_revision=1` with
 *  `{layoutJson, revision}` (P0 daemon half, `2a12ec7b`); an older daemon
 *  ignores the flag and answers with the bare layout string (or null). */
export async function layoutRevisionSupported(
  scope: ServerScope,
  projectId: string,
  workspaceId: string,
): Promise<boolean> {
  const res = await daemonCliGet<unknown>(scope, 'workspace-layouts/load', {
    project_id: projectId,
    workspace_id: workspaceId,
    with_revision: '1',
  })
  return (
    res !== null &&
    typeof res === 'object' &&
    typeof (res as { revision?: unknown }).revision === 'number'
  )
}

/** Z7/Z29: hand a Home row to the window's primary room. The request is
 *  keyed by the switcher id of the server the window is on NOW (`'local'`
 *  or `ConnectHost.id`), which is what the projects restore matches
 *  (`takeHostSelect`). */
export function promoteToPrimary(row: HomeRow): void {
  const active = useConnectHostStore.getState().activeHost
  requestHostSelect(active === 'local' ? 'local' : active.id, row)
}

/** An open's one sign-in, through the pool: one login per server (rooms and
 *  windows share it), 'signing-in' meanwhile, and every row and room
 *  follows it. Only "Sign in" for want of a login the saved password can
 *  make tries: a refused or blocked password and every other no stay with
 *  the sign-in view. Already fine (the login came back since the refused
 *  read, or a revive found it alive): 'landed', try again now. */
export async function signInForOpenWith(
  pool: Pick<HostPool, 'entry' | 'signInForPerson'>,
  hostKey: string,
  opts: { fromPerson: boolean } = { fromPerson: false },
): Promise<'landed' | 'waiting' | 'no'> {
  const auth = pool.entry(hostKey)?.auth
  if (auth === 'ok') return 'landed'
  if (auth !== 'signin-required' || !pool.signInForPerson) return 'no'
  const outcome = await pool.signInForPerson(hostKey, opts)
  return outcome === 'revived' || outcome === 'still-valid' ? 'landed' : outcome === 'waiting' ? 'waiting' : 'no'
}

/** Reach, login and version: what an open's tries compare. */
function poolStateWord(e: { reach: string; auth: string; boot?: { version?: string | null } | null } | undefined): string {
  return e ? `${e.reach}/${e.auth}/${e.boot?.version ?? ''}` : 'none'
}

/** The pool's failures that are a real no from the server: an open stops
 *  trying at once. The others (connecting, offline, restarting, signing in)
 *  pass, so an open tries again through them. */
const REFUSED_KINDS: ReadonlySet<RoomFailureKind> = new Set<RoomFailureKind>([
  'signin-required',
  'rotate-required',
  'kicked',
  'no-access',
  'removed',
  'version-too-old',
])

/** This window's Home rooms. */
export const homeRooms: HomeRooms = createHomeRooms({
  tiers: roomTiers,
  createRoom: createPinnedRoom,
  listProjects: fetchServerProjects,
  knowServer: async (hostKey) => {
    const known = hostPool.entry(hostKey)
    if (known?.boot?.version && known.reach === 'live') return
    // The check's own answer: a server that did not answer it is not run into
    // with the project list (the open tries again shortly, by itself).
    const checked = await hostPool.check(hostKey)
    if (checked.reach === 'offline' || checked.reach === 'unknown') throw new Error('no answer from the server (offline)')
    if (checked.reach === 'starting') throw new Error('the server is restarting')
  },
  serverRefused: (hostKey) => {
    const kind = roomFailure({ serverLabel: hostKey, entry: hostPool.entry(hostKey), saved: true, now: Date.now(), nextCheckAt: null })?.kind
    return kind !== undefined && REFUSED_KINDS.has(kind)
  },
  serverState: (hostKey) => poolStateWord(hostPool.entry(hostKey)),
  signInForOpen: (hostKey, opts) => signInForOpenWith(hostPool, hostKey, opts),
  onServerChange: (hostKey, fn) =>
    hostPool.store.subscribe((s, prev) => {
      if (poolStateWord(s.entries[hostKey]) !== poolStateWord(prev.entries[hostKey])) fn()
    }),
  floorCheck: (hostKey) => {
    const boot = hostPool.entry(hostKey)?.boot ?? null
    if (!boot) return null
    return { belowFloor: homeRoomVerdict(boot) === 'switch', version: boot.version }
  },
  serverLabel: (hostKey) => serverLabelForKey(hostKey),
  belowFloorText: (hostKey, version) => oldServerToastText(serverLabelForKey(hostKey), version),
  belowFloor: (row, hostKey, version, switchWindow) => {
    toastOldServerOnce(hostKey, version)
    if (switchWindow) switchWindowToRow(row)
  },
  keepAlive: (hostKey, projectId) => hostPool.keepRoomAlive(hostKey, projectId),
  scopeFor: (hostKey) => scopeForHost(hostKey),
  layoutRevisionSupported,
  onProjectsChanged: (scope, fn) => onProjectsChanged(scope, () => fn()),
  onAgentIdentityChanged: (scope, fn) => onAgentIdentityChanged(scope, fn),
  repairRows: (hostKey, projects) => {
    repairHomeRowsFromList(useHomesStore, hostKey, projects)
    // The room's list carries each agent's color (a recolor arrives as an
    // `agent_identity_changed` patch): the Home rows follow it.
    homeAvatarSync.noteListColors(
      hostKey,
      projects,
      useHomesStore.getState().homes.flatMap((h) => h.rows),
    )
  },
  avatarChanged: (hostKey, handle) => void homeAvatarSync.recheck([homeAddress(handle, hostKey)], 'changed'),
  promote: promoteToPrimary,
  now: () => Date.now(),
  setInterval: (fn, ms) => setInterval(fn, ms),
  clearInterval: (h) => clearInterval(h as ReturnType<typeof setInterval>),
})

// Z6/Z7 (supersedes Q1): a top-switcher change keeps the rooms. The
// subscriber fires on an `activeHostKey` change AND on a same-host session
// mint, so it compares Home host keys itself (Z29): a mint or a saved host
// re-keyed by id is the same server and closes nothing.
export function installWindowHostSwitch(rooms: Pick<HomeRooms, 'onWindowHostChanged'>): () => void {
  let lastHomeKey = activeHomeHostKey(useConnectHostStore.getState().activeHost)
  return onActiveHostChange(() => {
    const next = activeHomeHostKey(useConnectHostStore.getState().activeHost)
    const prev = lastHomeKey
    lastHomeKey = next
    void rooms.onWindowHostChanged(prev, next)
  })
}
installWindowHostSwitch(homeRooms)

/** React: the Home rooms state. */
export const useHomeRoomsStore = homeRooms.store

/** React: the address of the remote room on screen, or null. */
export function useShownHomeRoom(): string | null {
  return useHomeRoomsStore((s) => s.shown)
}
