// Whose a text is that somebody types: the login that was signed in when its
// file was opened. It is written under that login only.
//
//   - The same session is the same person, named or not. After another sign-in
//     it goes by the login's id (its name, on a server that says no id): whoever
//     signs in again goes on.
//   - Another login, or one the server hasn't named: nothing leaves. The text
//     is its author's, and is kept for them (save-model/drafts.ts).
//   - A page with no session of its own is nobody's: nothing leaves it.
//   - Asked in the one place every request passes last, where it takes its key
//     (`Author.scope`): also after waiting, and on every further try. The server
//     is asked who is here before a request takes one of its few connections.
//   - This computer's own server in the desktop app: nobody signs in there; what
//     was begun on it goes to no other server.

import { useMemo, useSyncExternalStore } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { onHostTokenSet } from '@/lib/connect-host-hooks'
import { HostSwitchedError } from '@/lib/daemon-cli'
import { within } from '@/lib/editor/save-model/within'
import { LOCAL_HOME_HOST, savedHostForKey } from '@/lib/host-key'
import { isWebClient } from '@/lib/is-web'
import { isNameOnly, isOwnComputer, loginOfSession, nameIsOf, nameLoginNow, nameSaid, onLoginKnown, sessionOf } from '@/lib/login-id'
import { stoppedSentence, type WhyStopped } from '@/lib/sign-in-words'
import { loadWhoami, WHOAMI_MS } from '@/lib/shared-whoami'
import { useConnectHostStore } from '@/stores/connect-host'

/** Nothing was sent: the text is of a login that isn't signed in, as far as is
 *  known. */
export class NotTheAuthorError extends Error {
  /** `askAgain`: it isn't known who is here. Whoever sends may ask, and try once more. */
  constructor(
    readonly askAgain = false,
    readonly why: WhyStopped = 'unsure',
  ) {
    super(stoppedSentence({ why, maybeDone: false }))
    this.name = 'NotTheAuthorError'
  }
}
export const isNotTheAuthor = (err: unknown): boolean => err instanceof NotTheAuthorError


/** `unknown`: the server hasn't said who is signed in now. It has, and nothing
 *  is known of who was then: `other`. `away`: the window shows another server. */
export type Here = 'same' | 'other' | 'unknown' | 'away'

/** One sign-in, as a text or a write remembers it. `name`: the one signed in
 *  with, should the server never have said more. */
interface Person {
  hostKey: string
  session: string | null
  name: string | null
}

export interface Author {
  /** Is the author signed in now? By what is known: no server is asked. */
  here: () => Here
  /** Is the author still signed in on the file's own server, wherever the
   *  window is? For what may be handed to them. */
  there: () => boolean
  /** The scope for everything that writes the text. */
  scope: ServerScope
  /** Null: this computer's own server, where nobody signs in. */
  person: Person | null
  /** Why it isn't theirs now, as far as that is certain. */
  why: () => WhyStopped
}

/** An automatic renewal with the saved name and password is the same login's:
 *  its session -> the one it goes on from. Never in a circle (`onHostTokenSet`). */
const renewed = new Map<string, string>()
/** Server and name -> the last session with a key. */
const lastOf = new Map<string, string>()
/** The id a session has by the server's word; null: none, or only a name. */
const idOf = (session: string): string | null => {
  const login = loginOfSession(session)
  return login !== null && !isNameOnly(login) ? login : null
}
/** The session and those it goes on from, the nearest first. It ends where the
 *  server named another id: whoever that was, it is somebody else. */
const chainOf = (session: string): string[] => {
  const chain = [session]
  let id = idOf(session)
  for (let from = renewed.get(session); from !== undefined && !chain.includes(from); from = renewed.get(from)) {
    const its = idOf(from)
    if (id !== null && its !== null && its !== id) break
    id ??= its
    chain.push(from)
  }
  return chain
}
const first = (session: string): string => chainOf(session).at(-1) as string
/** Whose a session is, by its own answer, else by the nearest before it. */
const loginBehind = (session: string): string | null => {
  const chain = chainOf(session)
  return loginOfSession(session) ?? chain.map(idOf).find((id) => id !== null) ?? chain.map(loginOfSession).find((l) => l !== null) ?? null
}
const placeOf = (hostKey: string, name: string): string => `${hostKey}\n${name}`
const plain = (name: string | null | undefined): string => (name ?? '').trim().toLowerCase()
const noteLast = (hostKey: string, name: string | null | undefined, session: string | null): void => {
  if (session !== null && plain(name) !== '' && !isWebClient()) lastOf.set(placeOf(hostKey, plain(name)), session)
}

// Before the saved entry changes: it still has the key and the name of before.
onHostTokenSet(({ hostKey, token, silent, username, prevUsername }) => {
  if (isWebClient()) return
  // Signed out: nothing goes on from that session.
  if (!token) return void lastOf.delete(placeOf(hostKey, plain(prevUsername)))
  const host = savedHostForKey(useConnectHostStore.getState().hosts, hostKey)
  if (!host) return
  const at = (name: string, key: string): string | null => sessionOf({ hostKey, isRemote: true, connectHost: () => ({ ...host, username: name, token: key }) })
  const next = at(username, token)
  if (next === null) return
  const name = plain(username)
  const before = host.token && plain(prevUsername) === name ? at(prevUsername, host.token) : (lastOf.get(placeOf(hostKey, name)) ?? null)
  // A person's own sign-in is asked about, also under the same name; and
  // without a name nobody can tell whose key went on.
  if (!silent) renewed.delete(next)
  else if (name !== '' && before !== null && before !== next && first(before) !== next) renewed.set(next, before)
  noteLast(hostKey, username, next)
})

/** Is `is` the person `was`? By what is known now. */
function compare(was: Person, is: Person): Exclude<Here, 'away'> {
  if (is.session === null) return 'unknown'
  if (was.session === null || was.hostKey !== is.hostKey) return 'other'
  // One session is one person, whatever is thought of the ones before it.
  if (is.session === was.session) return 'same'
  const [then, now] = [loginBehind(was.session), loginOfSession(is.session)]
  // Two ids the server named decide, whatever led from one session to the other.
  if (then !== null && now !== null && !isNameOnly(then) && !isNameOnly(now)) return then === now ? 'same' : 'other'
  if (first(is.session) === first(was.session)) return 'same'
  if (now === null) return 'unknown'
  const login = then ?? was.name
  if (login === null) return 'other'
  if (login === now) return 'same'
  // By the name alone: the server mustn't call this session anything else.
  return nameIsOf(is.hostKey, login, now) && (nameSaid(is.session) ?? login) === login ? 'same' : 'other'
}

/** The same person wrote both, as far as is known. */
export const samePerson = (a: Author, b: Author): boolean => (a.person === null || b.person === null ? a.person === b.person : compare(a.person, b.person) === 'same')

const personNow = (scope: ServerScope): Person => ({ hostKey: scope.hostKey, session: sessionOf(scope), name: nameLoginNow(scope) })

/** Nobody signs in on this computer's own server, and its person is still here
 *  whatever the window shows. But the window's scope moves on with it: what was
 *  begun here goes to no other server, and with no other server's key. */
function ofThisComputer(scope: ServerScope): Author {
  const here = (): Here => (isOwnComputer(scope) ? 'same' : 'away')
  const stays = (): void => {
    if (here() !== 'same') throw new HostSwitchedError(LOCAL_HOME_HOST, scope.connectionKey)
  }
  const creds: ServerScope['creds'] = async (how) => {
    stays()
    const key = await scope.creds(how)
    stays()
    return key
  }
  return { here, there: () => true, person: null, why: () => 'unsure', scope: Object.create(scope, { creds: { value: creds, enumerable: true } }) as ServerScope }
}

export function authorOf(scope: ServerScope): Author {
  if (isOwnComputer(scope)) return ofThisComputer(scope)
  const { connectionKey } = scope
  // The name signed in with, should the server never have said more of it. In a
  // browser only the server's word counts.
  const person = personNow(scope)
  noteLast(person.hostKey, scope.connectHost?.()?.username, person.session)
  // Who is signed in elsewhere says nothing about here. No session of its own,
  // then or now: that can be anybody.
  const here = (): Here => (scope.connectionKey !== connectionKey ? 'away' : compare(person, personNow(scope)))
  const there = (): boolean => {
    const at = here()
    if (at !== 'away') return at === 'same'
    // The window is elsewhere: that server's own entry says who is signed in there.
    const host = savedHostForKey(useConnectHostStore.getState().hosts, person.hostKey)
    return host !== null && compare(person, personNow({ hostKey: person.hostKey, isRemote: true, connectHost: () => host } as ServerScope)) === 'same'
  }
  const why = (): WhyStopped => {
    if (scope.connectionKey !== connectionKey) return 'unsure'
    const session = sessionOf(scope)
    if (session === null) return 'nobody'
    // Somebody else only by two ids the server named.
    const [then, now] = [person.session === null ? null : loginOfSession(person.session), loginOfSession(session)]
    return then !== null && now !== null && then !== now && !isNameOnly(then) && !isNameOnly(now) ? 'someone' : 'unsure'
  }
  const refuse = (at: Here): void => {
    if (at === 'away') throw new HostSwitchedError(connectionKey, scope.connectionKey)
    if (at !== 'same') throw new NotTheAuthorError(at === 'unknown', why())
  }
  const askWho = async (): Promise<boolean> => {
    if (here() === 'unknown' && sessionOf(scope) !== null) await within(loadWhoami(scope).catch(() => null), WHOAMI_MS)
    return here() !== 'unknown'
  }
  const creds: ServerScope['creds'] = async (how) => {
    if (!how?.now) await askWho()
    refuse(here())
    const key = await scope.creds(how)
    refuse(here())
    // The key of whoever is here at this moment, not of somebody in between.
    if (key.token !== (scope.connectHost?.()?.token ?? '')) throw new NotTheAuthorError(true)
    return key
  }
  return { here, there, person, why, scope: Object.create(scope, { creds: { value: creds, enumerable: true }, askWho: { value: askWho, enumerable: true } }) as ServerScope }
}

/** Changes with who is signed in, or with what is known of them. */
export function onWhoIsHere(fn: () => void): () => void {
  // That one is told before the store has the new key.
  const offs = [useConnectHostStore.subscribe(fn), onLoginKnown(fn), onHostTokenSet(() => queueMicrotask(fn))]
  return () => offs.forEach((off) => off())
}

export const useHere = (author: Author): Here => useSyncExternalStore(onWhoIsHere, author.here, author.here)

/** The scope for writes of what is typed into `what` for as long as it is shown. */
export function useAuthorScope(scope: ServerScope, what: string): ServerScope {
  // Another file is another text, with the author of its own time.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  return useMemo(() => authorOf(scope).scope, [scope, what])
}

/** Tests: a new start of the app. */
export function resetAuthorsForTests(): void {
  renewed.clear()
  lastOf.clear()
}
