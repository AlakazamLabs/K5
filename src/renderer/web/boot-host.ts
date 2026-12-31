/**
 * Hosted web client — force a single same-origin ConnectHost.
 *
 * The browser SPA is served (and the data plane proxied) from the same
 * origin. There is no local Tauri daemon_ws_url path: activeHost must
 * never be `'local'`. Seed the connect-host store from `window.location`
 * (+ this tab's session token) before ConnectionGate polls /boot-status.
 *
 * The tab's session is in sessionStorage, for a reload of the same tab, and
 * goes on every request and socket as `?token=`. Nothing secret is read from localStorage, and
 * boot deletes what older builds left there.
 */

import { forgetUnreadProjectsLists } from '@/lib/projects-list-cache'
import { activeHostKey, useConnectHostStore, withActiveHost, type ConnectHost } from '@/stores/connect-host'
import { isWebClient } from '@/lib/is-web'
import { purgeStoredWebSecrets, readWebSessionToken } from '@/web/session-token'
import { applyWebPageTitle } from '@/web/page-title'

/** Stable id for the forced same-origin host (not user-editable). */
export const WEB_ORIGIN_HOST_ID = 'web-same-origin'

/** This tab's session token (sessionStorage), or ''. Never a persistent
 *  browser copy: a new tab signs in again. */
function readStoredToken(): string {
  return readWebSessionToken()
}

/**
 * Build a ConnectHost for the page's own origin.
 * - hostname: location.hostname
 * - port: location.port, or 443/80 by protocol
 * - secure: true when https
 */
export function buildSameOriginHost(token = ''): ConnectHost {
  const loc = typeof window !== 'undefined' ? window.location : null
  const protocol = loc?.protocol ?? 'https:'
  const hostname =
    loc?.hostname && loc.hostname.length > 0 ? loc.hostname : 'localhost'
  const secure = protocol === 'https:'
  let port: number
  if (loc?.port && loc.port.length > 0) {
    port = Number(loc.port)
  } else {
    port = secure ? 443 : 80
  }
  if (!Number.isFinite(port) || port <= 0) {
    port = secure ? 443 : 80
  }

  // With a session, its name comes from the server (lib/signed-in-as.ts,
  // before the app is drawn), or is known here already. Without one, the
  // saved name fills in the sign-in form. The web client never remembers a
  // password, so `remember` is always false.
  const prev = useConnectHostStore
    .getState()
    .hosts.find((h) => h.id === WEB_ORIGIN_HOST_ID)

  return {
    id: WEB_ORIGIN_HOST_ID,
    label: hostname,
    hostname,
    port,
    secure,
    token,
    username: !token || prev?.token === token ? prev?.username : undefined,
    remember: false,
    lastConnectedAt: prev?.lastConnectedAt ?? null,
  }
}

/**
 * Seed / force the connect-host store onto the single same-origin remote.
 * Safe to call multiple times (idempotent for a given location + token).
 */
export function forceSameOriginHost(): ConnectHost {
  const token = readStoredToken()
  const host = buildSameOriginHost(token)

  const before = useConnectHostStore.getState()
  const { hosts } = before
  const without = hosts.filter((h) => h.id !== WEB_ORIGIN_HOST_ID)
  const nextHosts: ConnectHost[] = [host, ...without]

  useConnectHostStore.setState({
    ...withActiveHost(before, host, false),
    hosts: nextHosts,
    connectionStatus: 'connecting',
    recovery: { kind: 'connected' },
    pendingSignIn: null,
    signInBy: null,
  })

  return host
}

/**
 * Boot-time entry: only acts when VITE_WEB. Call from index.tsx before
 * ConnectionGate mounts so the first poll never hits the local path.
 */
export function bootWebHostIfNeeded(): void {
  if (!isWebClient()) return
  purgeStoredWebSecrets()
  applyWebPageTitle()
  const host = forceSameOriginHost()
  void forgetUnreadProjectsLists(activeHostKey(host))
}
