// Which login a server's session is, by the id that never changes
// (`GET /cli/auth/whoami`'s `id`): a name can be given to somebody else.
//
//   - This computer's own server in the desktop app: its owner, always.
//   - The owner key of a server: `owner`.
//   - A server that doesn't say an id yet: the name it gives, marked as one
//     (`name:alice`). Good for a file opened again, not for telling people
//     apart: whoever uses it checks `isNameOnly`.
//   - No answer from whoami ever: not known.
//
// A login is its id, never its name: one that was removed and made again under
// the same name is somebody else, on the server and here. So a session is one
// token's: after a new sign-in nothing is taken over from the one before, and
// the server says again who it is.
//
// Kept for the page only.

import type { ServerScope } from '@/kessel/server-scope'
import { isWebClient } from '@/lib/is-web'
import { homeHostKey } from '@/lib/host-key'
import { tokenFingerprint } from '@/lib/token-fingerprint'
import { type ConnectHost } from '@/stores/connect-host'

export const OWNER_LOGIN = 'owner'

type Scope = Pick<ServerScope, 'hostKey' | 'isRemote' | 'connectHost'>

/** One session, to compare and look up; holds a token on the web, so it is
 *  never stored or logged. Null: none of its own, only a browser's cookie, say. */
export function sessionOf(scope: Scope): string | null {
  if (isOwnComputer(scope)) return OWNER_LOGIN
  const host = scope.connectHost?.() ?? null
  if (!host?.token) return null
  if (isWebClient()) return `${scope.hostKey}\n${host.token}`
  return `${scope.hostKey}\n${host.username ? `name ${host.username.trim().toLowerCase()} ` : ''}key ${tokenFingerprint(host.token)}`
}

/** A page with nothing but the browser's cookie: that belongs to all its tabs,
 *  and can be another login's a moment later. No answer to it says who typed
 *  here, and none is kept. */
export const hasOnlyCookie = (scope: Scope): boolean => isWebClient() && sessionOf(scope) === null

export const isOwnComputer = (scope: Pick<ServerScope, 'isRemote'>): boolean => !scope.isRemote && !isWebClient()

/** Whom a whoami answer names; null: it doesn't say. */
export function loginIdFrom(whoami: unknown): string | null {
  const w = (whoami && typeof whoami === 'object' ? whoami : {}) as { id?: unknown; owner?: unknown }
  const id = typeof w.id === 'string' ? w.id.trim() : ''
  if (id) return whole(id) ? `id:${id}` : null
  return w.owner === true ? OWNER_LOGIN : nameLoginFrom(whoami)
}

/** It goes into the key of what is kept, whose parts a zero character divides. */
const whole = (part: string): boolean => !part.includes('\u0000')
const NAME = 'name:'
const nameLogin = (name: unknown): string | null => {
  const n = typeof name === 'string' ? name.trim().toLowerCase() : ''
  return n && whole(n) ? NAME + n : null
}
const nameLoginFrom = (whoami: unknown): string | null => nameLogin((whoami as { username?: unknown } | null)?.username)

/** The login is known by its name only: another person can have had it. */
export const isNameOnly = (login: string | null | undefined): boolean => !!login?.startsWith(NAME)

/** Server and name -> the first id it named for that name. A name whose id is
 *  another one since belongs to somebody else. Neither is a secret. */
const FIRST_IDS_KEY = 'k2.login-first-ids.v1'
let firstIds: Record<string, string> | null = null
function firstIdsNow(): Record<string, string> {
  // Read each time: another tab may have heard one first.
  try {
    const kept: unknown = JSON.parse(localStorage.getItem(FIRST_IDS_KEY) ?? '{}')
    if (kept && typeof kept === 'object' && !Array.isArray(kept)) firstIds = { ...firstIds, ...(kept as Record<string, string>) }
  } catch {
    /* what this page heard */
  }
  return (firstIds ??= {})
}
function noteFirstId(hostKey: string, name: string, login: string): void {
  const ids = firstIdsNow()
  if (isNameOnly(login) || login === OWNER_LOGIN || Object.hasOwn(ids, `${hostKey}\n${name}`)) return
  ids[`${hostKey}\n${name}`] = login
  try {
    localStorage.setItem(FIRST_IDS_KEY, JSON.stringify(ids))
  } catch {
    /* for this page only */
  }
}

/** Is what was kept under `name` (a `name:` login) this login's? By its id
 *  only if the server never named another one for that name. A server's owner
 *  key is nobody's name. */
export const nameIsOf = (hostKey: string, name: string, login: string): boolean =>
  isNameOnly(login) ? name === login : login !== OWNER_LOGIN && firstIdsNow()[`${hostKey}\n${name}`] === login

const known = new Map<string, string>()
/** The name the server gave with it. */
const names = new Map<string, string>()
const listeners = new Set<(session: string, login: string) => void>()

/** Is `login` the id of the one known as `was` by name only? The answer has to
 *  say that name with it. */
export const becomesId = (was: string, login: string, name: string | null): boolean =>
  isNameOnly(was) && !isNameOnly(login) && login !== OWNER_LOGIN && name === was

/** A whoami answered. `session` and `host` are from before it was asked: the
 *  answer is about the login that asked. */
export function noteLogin(session: string | null, host: ConnectHost | null, whoami: unknown): void {
  const login = loginIdFrom(whoami)
  if (session === null || login === null) return
  const name = nameLoginFrom(whoami)
  // A session is one login's for good; only its name can turn into its id, by
  // an answer that says both.
  const was = known.get(session)
  if (was !== undefined && was !== login && !becomesId(was, login, name)) return
  if (name && (names.get(session) ?? name) === name) {
    names.set(session, name)
    const at = session.indexOf('\n')
    if (at !== -1) noteFirstId(session.slice(0, at), name, login)
  }
  if (known.get(session) !== login) {
    known.set(session, login)
    for (const fn of [...listeners]) fn(session, login)
  }
}

/** The login the server named for that session since this page was opened. */
export const loginOfSession = (session: string): string | null => known.get(session) ?? null

/** The name the server gave with that session's login. */
export const nameSaid = (session: string | null): string | null => (session !== null && names.get(session)) || null

/** What the server said of `scope`'s session since this page was opened. */
export function loginSaid(scope: Scope): string | null {
  if (isOwnComputer(scope)) return OWNER_LOGIN
  const session = sessionOf(scope)
  return (session !== null && known.get(session)) || null
}

/** The login the server named for `scope`'s token. Null: it hasn't said. */
export function loginSure(scope: Scope): string | null {
  return loginSaid(scope)
}

/** The same without asking, else the name that signed in there: somebody else
 *  can have had that, so what was kept under it isn't offered by it. */
export function loginNow(scope: Scope): string | null {
  const sure = loginSure(scope)
  if (sure) return sure
  const host = isWebClient() ? null : (scope.connectHost?.() ?? null)
  return host?.token ? nameLogin(host.username) : null
}

/** Every way the login of a saved entry was kept here, as far as it is known. */
export function loginsOf(host: ConnectHost): Set<string> {
  const hostKey = homeHostKey(host)
  const sure = loginSure({ hostKey, isRemote: true, connectHost: () => host })
  const name = nameLogin(host.username)
  return new Set([sure, name && (sure === null || nameIsOf(hostKey, name, sure)) ? name : null].filter((l): l is string => l !== null))
}

/** The same login as it was kept while its server said no id; null: none. */
export function nameLoginNow(scope: Scope): string | null {
  if (isOwnComputer(scope)) return null
  const session = sessionOf(scope)
  if (session === null) return null
  return names.get(session) ?? (isWebClient() ? null : nameLogin(scope.connectHost?.()?.username))
}

/** A saved server without a name, only a key: its entry's id, which says no
 *  more than "the same saved connection". Desktop only. */
export function namelessConnection(scope: Scope): string | null {
  if (isWebClient() || isOwnComputer(scope)) return null
  const host = scope.connectHost?.() ?? null
  return host && !host.username ? host.id : null
}

/** A session's login became known. */
export function onLoginKnown(fn: (session: string, login: string) => void): () => void {
  listeners.add(fn)
  return () => void listeners.delete(fn)
}

/** Tests: forget what this page heard. */
export function resetLoginIdsForTests(): void {
  known.clear()
  names.clear()
  firstIds = null
}
