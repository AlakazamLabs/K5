// Whose the message boxes are on a server: the login there, by the id the
// server names (lib/login-id.ts), never by its name. While the server hasn't
// said, what is typed is this sign-in's own. A silent renewal goes on with the
// same sign-in; a person's new one is a new one, also under the same name.

import { useEffect, useSyncExternalStore } from 'react'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { onHostTokenSet } from '@/lib/connect-host-hooks'
import { savedHostForKey } from '@/lib/host-key'
import { isWebClient } from '@/lib/is-web'
import { hasOnlyCookie, isOwnComputer, loginOfSession, loginSure, nameIsOf, nameLoginNow, onLoginKnown, sessionOf } from '@/lib/login-id'
import { loadWhoami } from '@/lib/shared-whoami'
import { sessionMarkOf } from '@/lib/signed-in-as'
import { keyMark } from '@/lib/key-mark'
import { tokenFingerprint } from '@/lib/token-fingerprint'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

type Scope = Pick<ServerScope, 'hostKey' | 'isRemote' | 'connectHost'>

export interface SignIn {
  /** The same after a reload of the tab or a restart of the app. While nobody
   *  is signed in: this page's own, another one after each sign-in. */
  mark: string
  /** Null: the server hasn't said. */
  login: string | null
  /** Once it has: the marks of this and of earlier sign-ins that it was, also
   *  one whose answer came only after it had ended. In the desktop app one
   *  that never had an answer counts by the name typed at the sign-in, if that
   *  was never another login's (`nameIsOf`). */
  marks: readonly string[]
}
interface Kept extends SignIn {
  hostKey: string
  session: string | null
  name: string | null
}
const signIns = new Map<string, Kept>()
const wasOf = (k: Kept, login: string): boolean => {
  const said = k.login ?? (k.session === null ? null : loginOfSession(k.session))
  return said !== null ? said === login : k.session !== null && k.name !== null && nameIsOf(k.hostKey, k.name, login)
}

type Who = Pick<ConnectHost, 'username' | 'token'> | null
/** In this window's memory only. */
const print = (host: Who): string => tokenFingerprint(`${isWebClient() ? '' : (host?.username ?? '').trim().toLowerCase()}\n${host?.token ?? ''}`)

/** Null on this computer's own server: its boxes are its owner's. */
export function signInOf(scope: Scope): SignIn | null {
  if (isOwnComputer(scope)) return null
  const host = scope.connectHost?.() ?? null
  const key = `${scope.hostKey}\n${print(host)}`
  let s = signIns.get(key)
  if (!s) {
    // A browser's session has a mark that says nothing of its token. Where the
    // tab can't keep one, or nobody is signed in, this page's own: no two
    // sessions have the same.
    const kept = isWebClient() ? sessionMarkOf(scope) : keyMark('message-boxes', host?.username ?? '', host?.token ?? '')
    const mark = kept ?? `page-${crypto.randomUUID()}`
    signIns.set(key, (s = { mark, login: null, marks: [], hostKey: scope.hostKey, session: sessionOf(scope), name: nameLoginNow(scope) }))
  }
  const login = loginSure(scope) ?? s.login
  if (login !== null && login !== s.login) {
    s.login = login
    s.marks = [...new Set([s.mark, ...[...signIns.values()].filter((k) => k.hostKey === scope.hostKey && wasOf(k, login)).map((k) => k.mark)])]
  }
  return s
}

onHostTokenSet(({ hostKey, token, silent }) => {
  if (!token) return
  // Whoever signs out next leaves boxes of their own behind, not these.
  for (const [key, s] of signIns) if (s.hostKey === hostKey && s.session === null) signIns.delete(key)
  if (!silent) return
  const host = savedHostForKey(useConnectHostStore.getState().hosts, hostKey)
  if (!host?.token) return
  const before = signInOf({ hostKey, isRemote: true, connectHost: () => host })
  if (before) signIns.set(`${hostKey}\n${print({ ...host, token })}`, before as Kept)
})

/** `fn` whenever a sign-in or a login's name may have changed. */
export function onSignInChange(fn: () => void): () => void {
  const offs = [useConnectHostStore.subscribe(fn), onLoginKnown(fn)]
  return () => offs.forEach((off) => off())
}

/** The sign-in on `scope`'s server, drawn anew when it or its login changes.
 *  Another value: somebody signed in anew, so another box. Asks the server who
 *  it is when nobody has, unless `ask` is false (nothing can be typed there). */
export function useSignIn(scope: ServerScope | null, ask = true): string {
  const now = (): string => {
    const s = scope && signInOf(scope)
    return s ? JSON.stringify([s.mark, s.login]) : '["",""]'
  }
  const [mark, login] = JSON.parse(useSyncExternalStore(onSignInChange, now, now)) as [string, string | null]
  useEffect(() => {
    if (!ask || login !== null || !scope || !scope.connectHost?.()?.token || hasOnlyCookie(scope)) return
    loadWhoami(scope).catch((err: unknown) => console.debug('[sign-in-here] no answer:', err))
  }, [mark, login, scope, ask])
  return mark
}

/** Another value: another sign-in, or another server. A silent renewal goes on
 *  with the same one. Drawn anew at both. */
export function useSignInAt(scope: ServerScope): string {
  const now = (): string => `${scope.hostKey}\n${signInOf(scope)?.mark ?? ''}`
  return useSyncExternalStore(onSignInChange, now, now)
}

const personAt = (hostKey: string, login: string | null): string | null => (login === null ? null : `${hostKey}|${login}`)

/** Whose what a browser keeps for the page's own server is: '' in the desktop
 *  app, whose person it always is; null while the server hasn't said. */
export function webPersonKey(): string | null {
  if (!isWebClient()) return ''
  const scope = primaryScope()
  return personAt(scope.hostKey, signInOf(scope)?.login ?? null)
}

/** The same of whoever is here at this call; asks the server if need be. */
export async function askWebPersonKey(): Promise<string | null> {
  const known = webPersonKey()
  if (known !== null) return known
  const scope = primaryScope()
  const [session, { hostKey }] = [sessionOf(scope), scope]
  if (session === null) return null
  await loadWhoami(scope).catch((err: unknown) => console.debug('[sign-in-here] no answer:', err))
  return personAt(hostKey, loginOfSession(session))
}

/** Tests: a new start of the app. */
export function resetSignInsForTests(): void {
  signIns.clear()
}
