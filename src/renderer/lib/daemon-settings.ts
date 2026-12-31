// Phase 2 Unit 7a — daemon-direct App Settings client.
//
// Before this unit, `invoke('settings_{get,update,reset}')` walked
// through Tauri's `commands/settings.rs` which loaded + merged +
// wrote `~/.k2so/settings.json` in-process. Co-existing with the
// daemon's writers caused the F3 race: rotating companion creds in
// Tauri left live daemon-side sessions valid until TTL expired.
//
// Post-Unit-7a the daemon (`/cli/settings/{get,update,reset}`) is the
// sole writer. These helpers go straight at it from the renderer so:
//
// 1. The Tauri proxy shim (still present for back-compat) can be
//    dropped in Unit 7c without renderer churn.
// 2. The same code path works in K2 Connect mode where Tauri is
//    on Machine A and the daemon is on Machine B — there is no
//    `invoke('settings_*')` to call there.
//
// Shape matches `AppSettingsResponse` from `@shared/types`. The
// daemon returns the canonical post-merge state on every write, so
// callers can update local store state from the response without a
// follow-up read.

import { getDaemonWs, invalidateDaemonWs, daemonHttpBase, type DaemonWsAvailable } from '@/kessel/daemon-ws'
import { CLI_CONNECTED_RETRY_DELAYS_MS, withRemoteRetry } from '@/lib/remote-retry'
import type { AppSettingsResponse } from '@shared/types'
import { withCliTokenQuery, withDaemonFetch } from '@/web/session-token'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { begunBy, isLoginChanged, type BegunBy } from '@/lib/begun-by'
import { sessionOf } from '@/lib/login-id'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { hasConfirmToken, presenceAskOf } from '@/lib/presence-confirm'

const urlAt = (creds: DaemonWsAvailable, path: string): string => withCliTokenQuery(`${daemonHttpBase(creds)}${path}`, creds.token)

async function daemonUrl(own: ServerScope, path: string): Promise<string> {
  return urlAt(await getDaemonWs(own), path)
}

/** How often a read is asked again because somebody else signed in meanwhile. */
const READS = 3

/** GET `/cli/settings/get` — full settings snapshot.
 *
 *  Phase 2.5 fix (finding #547): retries once on a connection-level
 *  failure after invalidating the cached daemon creds. The renderer
 *  caches the daemon's port + token for the lifetime of the app
 *  process; if the daemon restarts and (pre-Sub-fix-A) rotates its
 *  port, the next call would otherwise route to a dead socket and
 *  the calling store would fall back to defaults — which the user's
 *  next interaction then persists, overwriting real settings.
 *  See `daemon-cli.ts` for the same pattern.
 *
 *  For whoever is here when it returns: an answer to an earlier login, or
 *  from the server the window has left, is asked for again. Nobody here, or
 *  another one every time: it throws.
 */
export async function settingsGet(): Promise<AppSettingsResponse> {
  for (let left = READS; ; left--) {
    try {
      return await begunBy(primaryScope()).run(readSettings, 'reads')
    } catch (err) {
      if (left <= 1 || !isLoginChanged(err) || sessionOf(primaryScope()) === null) throw err
    }
  }
}

function readSettings(scope: ServerScope): Promise<AppSettingsResponse> {
  return withConnRetry(async () => {
    const url = await daemonUrl(scope, '/cli/settings/get')
    const res = await fetch(url, withDaemonFetch({ method: 'GET' }))
    if (!res.ok) {
      const body = await res.text().catch(() => '')
      throw new Error(`settings_get ${res.status}: ${body}`)
    }
    return (await res.json()) as AppSettingsResponse
  })
}

/** A write's answer is the settings as its login sees them: once it is
 *  written, another one here by now gets them read anew. */
async function written(by: BegunBy, write: (own: ServerScope) => Promise<AppSettingsResponse>): Promise<AppSettingsResponse> {
  let done = false
  try {
    return await by.run(async (own) => {
      const got = await write(own)
      done = true
      return got
    })
  } catch (err) {
    if (!done || !isLoginChanged(err)) throw err
    return settingsGet()
  }
}

/** POST `/cli/settings/update` — deep-merges `updates` into settings.
 *  Returns the full post-merge `AppSettings`. It is written under the login
 *  that asked for it, or not at all. */
export async function settingsUpdate(
  updates: Record<string, unknown>,
  /** `keepalive`: sent as the page goes away. `onlyIf`: asked before every
   *  try; false gives up (the window has left that server). `by`: who asked,
   *  where that was read before (default: whoever is here now). */
  opts: { keepalive?: boolean; onlyIf?: () => boolean; by?: BegunBy } = {},
): Promise<AppSettingsResponse> {
  const by = opts.by ?? begunBy(primaryScope())
  // Read before anything is waited for: a page that goes away has no later.
  const known = opts.keepalive ? by.now() : null
  return written(by, (own) => writeSettings(updates, opts, own, known))
}

async function writeSettings(updates: Record<string, unknown>, opts: { keepalive?: boolean; onlyIf?: () => boolean }, own: ServerScope, known: DaemonWsAvailable | null): Promise<AppSettingsResponse> {
  // A page that is going away runs nothing after this call returns: the request leaves within it, to the address known
  // now. (A second try, where the page is still there, asks again like any other.)
  let first = known
  return withConnRetry(async () => {
    if (opts.onlyIf && !opts.onlyIf()) throw new Error('settings_update: the window has left that server')
    const url = first ? urlAt(first, '/cli/settings/update') : await daemonUrl(own, '/cli/settings/update')
    first = null
    const res = await fetch(
      url,
      withDaemonFetch({
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(updates),
        ...(opts.keepalive ? { keepalive: true } : {}),
      }),
    )
    if (!res.ok) {
      const body = await res.text().catch(() => '')
      // 0.46.20: raising a server-wide master (DNS, connections, remote
      // messages, agent email) takes the person present: one confirm, then
      // the same write once more (as daemonCliPost does for switches).
      const ask = hasConfirmToken(updates) ? null : presenceAskOf(refusalOf(res.status, body))
      if (ask) {
        const { presenceConfirm } = await import('@/lib/daemon-cli')
        const token = await presenceConfirm(own, ask)
        if (token) return writeSettings({ ...updates, confirmToken: token }, {}, own, null)
      }
      throw new Error(`settings_update ${res.status}: ${body}`)
    }
    return (await res.json()) as AppSettingsResponse
  })
}

/** A refusal body as the daemon-cli helpers read it (`{error: {code, …}}`). */
function refusalOf(status: number, body: string): DaemonHttpError | null {
  try {
    const e = (JSON.parse(body) as { error?: unknown }).error
    if (!e || typeof e !== 'object') return null
    const details = e as Record<string, unknown>
    return new DaemonHttpError(String(details.hint ?? ''), status, typeof details.code === 'string' ? details.code : null, details)
  } catch {
    return null
  }
}

/** POST `/cli/settings/reset` — restores defaults, deletes the Keychain
 *  companion password, invalidates every live companion session. */
export async function settingsReset(): Promise<AppSettingsResponse> {
  return written(begunBy(primaryScope()), (own) => withConnRetry(async () => {
    const url = await daemonUrl(own, '/cli/settings/reset')
    const res = await fetch(
      url,
      withDaemonFetch({
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: '{}',
      }),
    )
    if (!res.ok) {
      const body = await res.text().catch(() => '')
      throw new Error(`settings_reset ${res.status}: ${body}`)
    }
    return (await res.json()) as AppSettingsResponse
  }))
}

/** See `remote-retry.ts::withRemoteRetry` for the rationale: retry-on-network-
 *  error survives a remote daemon restart/update (dead pooled WKWebView
 *  socket) without an app relaunch. The `invalidateDaemonWs` hook fires before
 *  each retry so a rotated port/token is re-read. */
function withConnRetry<T>(op: () => Promise<T>): Promise<T> {
  return withRemoteRetry(op, { onRetry: invalidateDaemonWs, delaysMs: CLI_CONNECTED_RETRY_DELAYS_MS })
}
