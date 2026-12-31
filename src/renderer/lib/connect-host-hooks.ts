// Home M2 hooks on the saved-server list (MS28, MS61, MS62).
//
// `stores/connect-host.ts` fires these; the connection pool, the Home store
// and the host-prefixed storage subscribe. They live in their own module,
// free of runtime imports, so subscribers never need connect-host itself at
// module load (and tests that mock connect-host keep working).

import type { ConnectHost } from '@/stores/connect-host'

type SavedHostRekeyListener = (oldKey: string, newKey: string, host: ConnectHost) => void
const savedHostRekeyListeners = new Set<SavedHostRekeyListener>()

/** MS61: a saved server's host key changed (an edit of its hostname, port
 *  or scheme, in this window or another one). Listeners move Home rows,
 *  host-prefixed keys and pool entries from `oldKey` to `newKey`. */
export function onSavedHostRekey(fn: SavedHostRekeyListener): () => void {
  savedHostRekeyListeners.add(fn)
  return () => {
    savedHostRekeyListeners.delete(fn)
  }
}

export function fireSavedHostRekey(oldKey: string, newKey: string, host: ConnectHost): void {
  for (const fn of [...savedHostRekeyListeners]) fn(oldKey, newKey, host)
}

/** What `loginToHost` reports once a login lands. */
export interface LoginLanded {
  host: ConnectHost
  token: string
  mustChangePassword: boolean
  /** An automatic sign-in with the saved name and password (a revival), not
   *  a person's own sign-in. */
  silent?: boolean
}

/** A saved server's token is about to be replaced (`setHostToken`). `silent`:
 *  by an automatic sign-in with its saved name and password. Fired before
 *  the store changes, so a listener knows whose the new token is when the
 *  change arrives. */
export interface HostTokenSet {
  hostKey: string
  token: string
  silent: boolean
  /** The name the new token goes with, and the saved one it had until now;
   *  '' where there is none. (The saved entry still has the earlier one.) */
  username: string
  prevUsername: string
}
type HostTokenSetListener = (event: HostTokenSet) => void
const hostTokenSetListeners = new Set<HostTokenSetListener>()

export function onHostTokenSet(fn: HostTokenSetListener): () => void {
  hostTokenSetListeners.add(fn)
  return () => {
    hostTokenSetListeners.delete(fn)
  }
}

export function fireHostTokenSet(event: HostTokenSet): void {
  for (const fn of [...hostTokenSetListeners]) fn(event)
}

/** An automatic sign-in with a server's saved name and password is under way
 *  (lib/auto-sign-in.ts): `begin` before it, `end` after. The connection
 *  pool binds what it brings to the session it began in. */
interface SilentLoginListener {
  /** Returns this sign-in's own id, handed back to `end`. */
  begin(hostKey: string): number
  end(hostKey: string, id: number): void
}
const silentLoginListeners = new Set<SilentLoginListener>()

export function onSilentLogin(fn: SilentLoginListener): () => void {
  silentLoginListeners.add(fn)
  return () => {
    silentLoginListeners.delete(fn)
  }
}

export async function asSilentLogin<T>(hostKey: string, run: () => Promise<T>): Promise<T> {
  const begun = [...silentLoginListeners].map((l) => [l, l.begin(hostKey)] as const)
  try {
    return await run()
  } finally {
    for (const [l, id] of begun) l.end(hostKey, id)
  }
}

type LoginLandedListener = (event: LoginLanded) => void
const loginLandedListeners = new Set<LoginLandedListener>()

/** MS28: every successful `POST /cli/auth/login` (automatic or by click)
 *  lands here. The cross-window sync broadcasts it and clears that server's
 *  automatic-login blocks. */
export function onLoginLanded(fn: LoginLandedListener): () => void {
  loginLandedListeners.add(fn)
  return () => {
    loginLandedListeners.delete(fn)
  }
}

export function fireLoginLanded(event: LoginLanded): void {
  for (const fn of [...loginLandedListeners]) fn(event)
}

/** A saved server's session token changes (signed in, signed out, or replaced
 *  by another login). Pinned scopes on that server drop the prior login's
 *  cached state right away instead of waiting for a socket hello. */
export interface SavedHostSessionChange {
  hostKey: string
  /** True when a usable (non-empty, non-restricted) token is held. */
  signedIn: boolean
}

type SavedHostSessionListener = (event: SavedHostSessionChange) => void
const savedHostSessionListeners = new Set<SavedHostSessionListener>()

export function onSavedHostSessionChange(fn: SavedHostSessionListener): () => void {
  savedHostSessionListeners.add(fn)
  return () => {
    savedHostSessionListeners.delete(fn)
  }
}

export function fireSavedHostSessionChange(event: SavedHostSessionChange): void {
  for (const fn of [...savedHostSessionListeners]) fn(event)
}
