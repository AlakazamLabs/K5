// Home M2 — the app's connection pool and its wiring.
//
// `lib/host-pool.ts` is the pure pool (every dependency injected, so tests
// can run several "windows" side by side). This module builds the one pool
// this webview uses, over the real connect-host store, keychain, login lease
// and Tauri events, and wires it in:
//   - `daemonCli*` on a pinned scope for another server revives through it
//     (`setPinnedAuthRecovery`);
//   - a saved server's re-key (MS61) drops the old key's entry;
//   - a login that lands anywhere is broadcast (MS28), and other windows'
//     broadcasts are applied (`installHostSessionSync`, from ConnectionGate).

import { emit, listen } from '@tauri-apps/api/event'
import { daemonHttpBase, getLocalDaemonWs } from '@/kessel/daemon-ws'
import { noteServerVersion, scopeForHost, setOwnerKeyProbe } from '@/kessel/server-scope'
import { daemonCliPost, withHostCliSlot } from '@/lib/daemon-cli'
import {
  setPinnedAuthRecovery,
  setPoolRoleRefusalSink,
  setPoolSocketCloseSink,
  setPoolStatusSource,
} from '@/lib/pool-hooks'
import { homeHostKey, savedHostForKey } from '@/lib/host-key'
import { createHostPool, type BootBody, type HostPool, homeLoginUnconfirmed } from '@/lib/host-pool'
import { loginCoordinator, WINDOW_INSTANCE_ID } from '@/lib/host-login-coord'
import { autoSignIn, savedPasswordFor } from '@/lib/auto-sign-in'
import { createHostSessionSync, type HostSessionEvent } from '@/lib/host-session-sync'
import { isWebClient } from '@/lib/is-web'
import { endSession } from '@/lib/owed-sign-outs'
import { onLoginLanded, onSavedHostRekey, onHostTokenSet, onSilentLogin } from '@/lib/connect-host-hooks'
import { CLI_CONNECTED_RETRY_DELAYS_MS, withRemoteRetry } from '@/lib/remote-retry'
import { noteServerId } from '@/lib/server-ids'
import { noteServerCli } from '@/lib/server-cli'
import { bootStatusUrl, shouldRetryWithoutToken } from '@/lib/boot-status-view'
import {
  connectHostsLoaded,
  forgetToken,
  hostBaseUrl,
  resolveToken,
  useConnectHostStore,
  type ConnectHost,
  type LoginResult,
} from '@/stores/connect-host'

const REQUEST_TIMEOUT_MS = 5_000
/** How long a check of another server waits for the keychain tokens at
 *  boot before it goes on with what it has (a webview without the gate
 *  never hydrates). */
const LOGINS_READY_CAP_MS = 5_000

let loginsReady: Promise<void> | null = null

function windowHostKey(): string {
  return homeHostKey(useConnectHostStore.getState().activeHost)
}

export const hostPool: HostPool = createHostPool({
  hosts: () => useConnectHostStore.getState().hosts,
  windowHostKey,
  localCreds: async () => {
    if (isWebClient()) throw new Error('no local daemon on the web client')
    const c = await getLocalDaemonWs()
    return { base: daemonHttpBase(c), token: c.token }
  },
  // The pool's own requests share the per-server `/cli` cap (MS25) and
  // the connected one-quick-retry schedule `[0]` (MS23).
  http: (hostKey, url, init) =>
    withHostCliSlot(scopeForHost(hostKey), () =>
      withRemoteRetry(() => fetch(url, { ...init, signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS) }), {
        delaysMs: CLI_CONNECTED_RETRY_DELAYS_MS,
      }),
    ),
  bootStatus: async (hostKey, base, token) => {
    try {
      return await withHostCliSlot(scopeForHost(hostKey), () =>
        withRemoteRetry(
          async () => {
            const tokenSent = token.length > 0
            let res = await fetch(bootStatusUrl(base, tokenSent ? token : null), {
              method: 'GET',
              signal: AbortSignal.timeout(4_000),
            })
            // A ≤0.46.2 daemon 403s a must-change-password session on every
            // path: retry once without the token (its body is full anyway).
            if (shouldRetryWithoutToken(tokenSent, res.status)) {
              res = await fetch(bootStatusUrl(base, null), {
                method: 'GET',
                signal: AbortSignal.timeout(4_000),
              })
            }
            if (!res.ok) return null
            const body = (await res.json()) as BootBody & { serverId?: unknown }
            // homes-sync-v1: remember which box this host is (Home rows
            // sync as `handle::<serverId>`).
            noteServerId(hostKey, body?.serverId)
            noteServerCli(hostKey, body)
            return body
          },
          { delaysMs: CLI_CONNECTED_RETRY_DELAYS_MS },
        ),
      )
    } catch {
      // Unreachable after the one quick retry: offline.
      return null
    }
  },
  // Through the gate: a refused saved password is not read again.
  resolvePassword: async (hostId, forOpen) => {
    const saved = useConnectHostStore.getState().hosts.find((h) => h.id === hostId)
    return saved ? savedPasswordFor(saved, forOpen) : null
  },
  // Through the one automatic sign-in gate: the pool already holds the
  // lease and spent the budget (`leased`), and shares the in-flight try
  // with any other caller in this window. A skipped try reads as no answer.
  login: async (host, password, forOpen): Promise<LoginResult> => {
    // The saved name and password signing in again: a silent sign-in (the
    // same person), bound to this request (connect-host-hooks).
    const r = await autoSignIn(host, password, forOpen ? { leased: true, forOpen, revival: true } : { leased: true, revival: true })
    return !r.ok && r.kind === 'skipped' ? { ok: false, kind: 'server', reason: r.reason } : (r as LoginResult)
  },
  dropSessionInMemory: (hostId) => useConnectHostStore.getState().dropSessionInMemory(hostId),
  // Boot: no check reads a saved server's login before the keychain tokens
  // are in memory (else it reads "Sign in" or posts a needless login).
  loginsReady: () =>
    (loginsReady ??= Promise.race([
      connectHostsLoaded(),
      new Promise<void>((resolve) => setTimeout(resolve, LOGINS_READY_CAP_MS)),
    ])),
  coord: loginCoordinator,
  noteVersion: noteServerVersion,
  // MS39: on THAT server's scope, so its cap, its login and its one
  // revive-and-replay apply; never the window's server.
  activate: async (hostKey, projectId) => {
    await daemonCliPost(scopeForHost(hostKey), 'projects/activate', { projectId })
  },
  now: () => Date.now(),
  // Voice & Chat only (§8.1): keep the saved host's non-secret hint in step
  // with every whoami, so the switcher hides it before the next check.
  noteRole: (hostKey, role) => {
    const state = useConnectHostStore.getState()
    const saved = savedHostForKey(state.hosts, hostKey)
    if (saved) state.setHostAccess(saved.id, role)
  },
})

// Home never sends a server its owner key: the pool's whoami says which
// saved servers are held by it (`owner: true`).
// Home uses a remote server only once its whoami, read with the token held
// now, said `owner: false`; anything else (owner key, unknown, not checked
// yet, another token) is refused.
setOwnerKeyProbe((hostKey, token) => homeLoginUnconfirmed(hostPool.entry(hostKey), token))

// What a server says is for the login that asked: when the saved logins
// change (a sign-in as someone else, a sign-out, an expired session) that
// server starts a new session at once, before any answer, and what its Grok
// Bots told the old login goes with it.
// At start, the logins already held are the ones the entries will be read
// with (so their first change is seen as one).
hostPool.syncLogins()
useConnectHostStore.subscribe((state, prev) => {
  if (state.hosts !== prev.hosts) hostPool.syncLogins()
})
// What other stores kept for a server's ended session goes on
// `onSessionChange`: stores/session-end.ts listens, from the app's boot
// (those stores can't be imported here without a cycle).
// A silent sign-in (the saved name and password) is the same person, bound
// to its own request and token: the pool hears it begin, and whose the
// token is before the saved list changes.
onSilentLogin({ begin: (k) => hostPool.beginSilentLogin(k), end: (k, id) => hostPool.endSilentLogin(k, id) })
onHostTokenSet((e) => {
  if (e.silent) hostPool.noteSilentToken(e.hostKey, e.token)
})

// MS10 / MS77: a pinned scope's refused request revives through the pool.
setPinnedAuthRecovery(async (scope) =>
  (await hostPool.revive(scope.hostKey)) === 'revived' ? 'revived' : 'not-revived',
)

// 0.43.2 Z19: the top bar of a focused Home room reads that server's reach,
// login and role from here.
setPoolStatusSource(hostPool.store)

// MS61: a re-keyed server starts over under its new key.
onSavedHostRekey((oldKey) => hostPool.forget(oldKey))

const sessionSync = createHostSessionSync({
  windowId: WINDOW_INSTANCE_ID,
  emit: (event, payload) => emit(event, payload),
  listen: async (event, handler) => {
    const unlisten = await listen<HostSessionEvent>(event, (e) => handler(e.payload))
    return unlisten
  },
  hosts: () => useConnectHostStore.getState().hosts,
  windowHostKey,
  resolveToken,
  setHostToken: (hostId, token, opts) => useConnectHostStore.getState().setHostToken(hostId, token, opts),
  dropSessionInMemory: (hostId) => useConnectHostStore.getState().dropSessionInMemory(hostId),
  coord: loginCoordinator,
  pool: hostPool,
})

onLoginLanded((event) => sessionSync.loginLanded(event))

let installed: Promise<() => void> | null = null

/** Listen for other windows' logins and sign-outs. Once per webview. */
export function installHostSessionSync(): Promise<() => void> {
  if (isWebClient()) return Promise.resolve(() => {})
  if (!installed) {
    installed = sessionSync.install().catch((err: unknown) => {
      console.warn('[host-session] could not listen for other windows:', err)
      installed = null
      return () => {}
    })
  }
  return installed
}

// Voice & Chat only (§7): a 403 `role_required` re-reads the role.
setPoolRoleRefusalSink((hostKey) => {
  void hostPool.refreshRole(hostKey)
})

// MS71: every daemon socket close reaches the pool.
setPoolSocketCloseSink((hostKey, code) => hostPool.noteSocketClose(hostKey, code))

/**
 * `POST /cli/auth/logout` on `base` with `token` in the Authorization
 * header, never in the URL (a URL lands in proxy and server logs). `init`
 * adds the caller's own fetch options (a timeout, the web client's cookie
 * flags); the method, body and the two headers are this function's.
 */
export function postLogout(base: string, token: string, init: RequestInit = {}): Promise<Response> {
  const headers = new Headers(init.headers as HeadersInit | undefined)
  headers.set('Content-Type', 'application/json')
  if (token.length > 0) headers.set('Authorization', `Bearer ${token}`)
  return fetch(`${base}/cli/auth/logout`, { ...init, method: 'POST', headers, body: '{}' })
}

/**
 * The user signs out of a saved server from Settings (an explicit gesture,
 * so the keychain token may go — MS36). Forgets the token in memory and in
 * the keychain at once, whatever the server says, keeps the remembered
 * password, blocks automatic re-login until the next sign-in in any window,
 * tells the other windows, and logs this session out on the server; one it
 * can't reach is tried again (lib/owed-sign-outs.ts).
 */
export async function signOutOfHost(host: ConnectHost): Promise<void> {
  const hostKey = homeHostKey(host)
  loginCoordinator.setBlock(hostKey, 'signed-out')
  const token = host.token
  useConnectHostStore.getState().dropSessionInMemory(host.id)
  hostPool.noteSignedOut(hostKey)
  sessionSync.signedOut(host)
  // Before the server is asked: that can take seconds, and by then the saved
  // one can be a newer sign-in's.
  await forgetToken(host.id)
  if (token.length === 0) return
  const base = hostBaseUrl(host)
  await endSession(host.label, () => postLogout(base, token, { signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS) }))
}

/** Test-only: forget every pool entry. */
export function __resetHostPoolForTests(): void {
  hostPool.store.setState({ entries: {} })
}
