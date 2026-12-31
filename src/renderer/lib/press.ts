// One press on a menu: where the window was when the person pressed, taken
// at the click before anything is waited for. Everything after the click
// asks the press, never the live room, where to read, write or open:
//
//   - `scope`: the server the press was on, pinned, so a request still goes
//     there after the window moved (and `gone()` says it moved);
//   - `gone()`: what changed since, or null. Several at once come in this
//     order: the room closed, another server, another sign-in, another
//     workspace;
//   - `onGone(fn)`: told once, the moment one of those happens.
//
// A sign-in is who is signed in, by server and name (`loginOn`), never a
// token: the press keeps no token and compares none. Signed out in between
// counts, also when the same person is back by now, as does the same person
// signing in again: on the window's own server by its session count (it
// moves at least for a person's own new sign-in, and may move for more, such
// as a sign-out or another server; any move counts); on another server by a
// sign-in that isn't the automatic one.

import type { Room } from '@/stores/room'
import type { TabsRoomApi } from '@/stores/tabs-state'
import { useConnectHostStore, type ConnectHostState } from '@/stores/connect-host'
import { connectedLogin, sameLogin } from '@/lib/connected-login'
import { onHostTokenSet } from '@/lib/connect-host-hooks'
import { isWebClient } from '@/lib/is-web'
import { scopeForHost, type ServerScope } from '@/kessel/server-scope'

export type GoneReason = 'closed' | 'server' | 'login' | 'workspace'

/** What a press reads of a room: the room's server, its workspace, its tabs
 *  (for a workspace change and for the room closing). */
export type PressRoom = Pick<Room, 'scope' | 'roomId'> & {
  tabs: Pick<Room['tabs'], 'subscribe'> & { room: Pick<TabsRoomApi, 'isDisposed' | 'onDisposed'> }
}

export interface Press {
  /** That server, also once the window is on another. */
  readonly scope: ServerScope
  /** Its name, in "Made … on …". */
  readonly label: string
  /** The folder and column it was pressed in. */
  readonly cwd: string
  readonly group: number
  /** What changed since the press, or null: nothing did. */
  gone(): GoneReason | null
  /** `fn` once, when something changes; returns a stop. */
  onGone(fn: (reason: GoneReason) => void): () => void
}

type Logins = Pick<ConnectHostState, 'activeHost' | 'hosts' | 'restrictedHosts'>

/** Who is signed in on a scope's own server, or null while nobody is: the
 *  server and the name (an older login saved without one: its token's
 *  fingerprint, so a refreshed token reads as another login). Never a token. */
export function loginOn(scope: ServerScope, state: Logins = useConnectHostStore.getState()): string | null {
  if (scope.isPrimary) return connectedLogin(state)
  if (!scope.isRemote) return 'local'
  const host = scope.connectHost()
  return host ? connectedLogin({ activeHost: host, restrictedHosts: state.restrictedHosts }) : null
}

/** What a track compares: who is signed in on the scope's own server and,
 *  for the window's own, also the saved login a request pinned to that
 *  server sends with (signing out there clears that one first). */
function signedIn(scope: ServerScope, state: Logins): string {
  const own = loginOn(scope, state) ?? ''
  if (!scope.isPrimary || !scope.isRemote) return own
  return `${own}\u0000${loginOn(scopeForHost(scope.hostKey), state) ?? ''}`
}

// What has changed since: one count per server ('window' for the window's
// own) of server switches and sign-in changes, kept by a single listener on
// the connect-host store, so a change that came and went still counts.
interface Track {
  scope: ServerScope
  server: string
  login: string | null
  epoch: number
  servers: number
  logins: number
}
const tracks = new Map<string, Track>()
let listening = false

function trackKey(scope: ServerScope): string {
  return scope.isPrimary ? 'window' : scope.hostKey
}

function listen(): void {
  if (listening) return
  listening = true
  useConnectHostStore.subscribe((state) => {
    for (const t of tracks.values()) {
      const server = t.scope.connectionKey
      const login = signedIn(t.scope, state)
      if (server !== t.server) {
        t.server = server
        t.servers++
      }
      if (!sameLogin(login, t.login) || (t.scope.isPrimary && state.sessionEpoch !== t.epoch)) t.logins++
      t.login = login
      t.epoch = state.sessionEpoch
    }
  })
  // A person's own sign-in (not the automatic one), even as the same person,
  // on that server's track and, when it's the window's own server, on the
  // window's. Only the event: no token read.
  onHostTokenSet((event) => {
    if (event.silent) return
    const t = tracks.get(event.hostKey)
    if (t) t.logins++
    const w = tracks.get('window')
    if (w && w.scope.isRemote && w.scope.hostKey === event.hostKey) w.logins++
  })
}

function track(scope: ServerScope): Track {
  listen()
  const key = trackKey(scope)
  let t = tracks.get(key)
  if (!t) {
    const state = useConnectHostStore.getState()
    t = { scope, server: scope.connectionKey, login: signedIn(scope, state), epoch: state.sessionEpoch, servers: 0, logins: 0 }
    tracks.set(key, t)
  }
  return t
}

/** Where this server's sign-ins stand: changes whenever `gone()` would say
 *  another server or sign-in since. For what a view shows (it belongs to one
 *  of these, and ends with it). Holds no token. */
export function signInMark(scope: ServerScope): string {
  const t = track(scope)
  // A change the listener hasn't counted yet counts already.
  const ahead = sameLogin(signedIn(scope, useConnectHostStore.getState()), t.login) ? 0 : 1
  return [scope.connectionKey, t.servers, t.logins + ahead].join('\n')
}

/** `fn` whenever a sign-in mark may have moved: the connect-host store
 *  changed, or a person's own sign-in was announced (that event alone can
 *  move a mark). Returns a stop. */
export function onSignInMark(fn: () => void): () => void {
  listen()
  const offStore = useConnectHostStore.subscribe(() => fn())
  const offSet = onHostTokenSet(() => fn())
  return () => {
    offStore()
    offSet()
  }
}

// Each room's moves to another workspace, counted as they happen, so one
// there and back again still counts. One listener per room's tabs.
const moves = new WeakMap<PressRoom['tabs'], { at: string | null; count: number }>()
function workspaceMoves(room: PressRoom): { at: string | null; count: number } {
  let w = moves.get(room.tabs)
  if (!w) {
    const made = { at: room.roomId(), count: 0 }
    w = made
    moves.set(room.tabs, made)
    room.tabs.subscribe(() => {
      const id = room.roomId()
      if (id !== made.at) {
        made.at = id
        made.count++
      }
    })
  }
  return w
}

/** A request to the window's own server keeps going to that server after
 *  the window switched (`gone()` says so first). On the web: one server. */
function pinned(scope: ServerScope): ServerScope {
  if (!scope.isPrimary || isWebClient()) return scope
  const at = scopeForHost(scope.hostKey)
  return at.isRemote && !at.connectHost() ? scope : at
}

/** Take the press: at the click, before any await. */
export function takePress(room: PressRoom, where: { cwd: string; group: number }): Press {
  const t = track(room.scope)
  const w = workspaceMoves(room)
  const at = { server: room.scope.connectionKey, servers: t.servers, login: signedIn(room.scope, useConnectHostStore.getState()), logins: t.logins, workspace: room.roomId(), moves: w.count }
  const scope = pinned(room.scope)
  const label = room.scope.isRemote ? room.scope.label : 'this computer'
  const gone = (): GoneReason | null => {
    if (room.tabs.room.isDisposed()) return 'closed'
    if (room.scope.connectionKey !== at.server || t.servers !== at.servers) return 'server'
    if (!sameLogin(signedIn(room.scope, useConnectHostStore.getState()), at.login) || t.logins !== at.logins) return 'login'
    if (room.roomId() !== at.workspace || w.count !== at.moves) return 'workspace'
    return null
  }
  const onGone = (fn: (reason: GoneReason) => void): (() => void) => {
    // Already: told now, and nothing is left listening.
    const now = gone()
    if (now) {
      fn(now)
      return () => {}
    }
    let done = false
    const stops: Array<() => void> = []
    const stop = (): void => {
      done = true
      for (const s of stops.splice(0)) s()
    }
    const check = (): void => {
      if (done) return
      const reason = gone()
      if (!reason) return
      stop()
      fn(reason)
    }
    stops.push(useConnectHostStore.subscribe(check), onHostTokenSet(() => queueMicrotask(check)), room.tabs.subscribe(check), room.tabs.room.onDisposed(check))
    return stop
  }
  return { scope, label, cwd: where.cwd, group: where.group, gone, onGone }
}

/** What changed, in the words that follow "Stopped before …: ". */
export const GONE_WORDS: Record<GoneReason, string> = {
  server: 'this window went to another server',
  workspace: 'this window went to another workspace',
  login: 'the sign-in here has changed',
  closed: 'its workspace was closed',
}

/** Tests: forget what was tracked (the store's own reset doesn't). */
export function __resetPressForTests(): void {
  tracks.clear()
}
