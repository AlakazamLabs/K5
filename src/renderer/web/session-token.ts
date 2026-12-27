/**
 * Browser-side session helpers for the hosted web client.
 * No store imports — safe for connect-host + boot-host + daemon-cli.
 *
 * Phase 2b (PRD hosted-web-client §2.3): when `VITE_WEB` is true the SPA
 * authenticates via HttpOnly `k2_session` cookie + `X-K2-Client: web`
 * (CSRF) instead of `?token=` on HTTP. The login JSON body still returns
 * a session token which we keep in memory / sessionStorage for:
 *   - pragmatic WebSocket query auth (browsers send cookies on same-origin
 *     WS upgrades too, but in-memory token covers edge proxies / reload
 *     races while the cookie is settling)
 *   - a reload of the same tab before the first cookie-authenticated request
 * Nothing secret is kept in localStorage (see {@link purgeStoredWebSecrets}).
 *
 * Desktop (`!VITE_WEB`) never uses these cookies or headers.
 */

import { isWebClient } from '@/lib/is-web'

/** sessionStorage key for the live session bearer after login. */
export const WEB_SESSION_TOKEN_KEY = 'k2_web.session_token'

/** sessionStorage key for this session's mark ({@link webSessionMark}). */
const WEB_SESSION_MARK_KEY = 'k2_web.session_mark'

/** CSRF / client-identity header required by the daemon on cookie-only
 *  mutating `/cli/*` requests (PRD §2.3). */
export const K2_WEB_CLIENT_HEADER = 'X-K2-Client'
export const K2_WEB_CLIENT_VALUE = 'web'

/**
 * Key prefix older web builds used for `k2_secret_*` values in
 * localStorage. Nothing writes it any more; {@link purgeStoredWebSecrets}
 * removes whatever is left on load.
 */
export const WEB_SECRET_STORAGE_PREFIX = 'k2_secret:'

/**
 * Hosted web rule: no long-lived secret lives in persistent browser
 * storage. Session bearers are kept in memory and, for a reload of the
 * same tab, in `sessionStorage`; the HttpOnly `k2_session` cookie is the
 * server's own copy. Passwords and refresh tokens are never kept.
 *
 * Cleanup on load: delete every `k2_secret:*` localStorage key and the
 * old localStorage copy of the session token. Returns the removed keys.
 * Desktop never calls this (its secrets are in the OS keychain).
 */
export function purgeStoredWebSecrets(
  storage: Storage | undefined = typeof localStorage !== 'undefined' ? localStorage : undefined,
): string[] {
  if (!storage) return []
  const doomed: string[] = []
  try {
    for (let i = 0; i < storage.length; i++) {
      const key = storage.key(i)
      if (key === null) continue
      if (key.startsWith(WEB_SECRET_STORAGE_PREFIX) || key === WEB_SESSION_TOKEN_KEY) {
        doomed.push(key)
      }
    }
    for (const key of doomed) storage.removeItem(key)
  } catch {
    /* storage disabled — nothing readable to remove */
  }
  return doomed
}

/** Persist (or clear) the tab-session token used on reload / WS. */
export function persistWebSessionToken(token: string): void {
  if (!isWebClient()) return
  try {
    if (typeof sessionStorage === 'undefined') return
    if (token !== readWebSessionToken()) sessionStorage.removeItem(WEB_SESSION_MARK_KEY)
    if (token.length > 0) sessionStorage.setItem(WEB_SESSION_TOKEN_KEY, token)
    else sessionStorage.removeItem(WEB_SESSION_TOKEN_KEY)
  } catch {
    /* private mode / disabled */
  }
}

/** This tab's session token (sessionStorage only), or ''. */
export function readWebSessionToken(): string {
  try {
    if (typeof sessionStorage !== 'undefined') {
      const s = sessionStorage.getItem(WEB_SESSION_TOKEN_KEY)
      if (s && s.length > 0) return s
    }
  } catch {
    /* ignore */
  }
  return ''
}

/**
 * A random mark for the session `token` of this page: the same after a reload,
 * another one after every sign-in, and nothing of the token in it. What is
 * saved in this browser carries it to say which session wrote it. Null when
 * this tab doesn't hold that session.
 */
export function webSessionMark(token: string): string | null {
  if (!token || readWebSessionToken() !== token) return null
  try {
    const had = sessionStorage.getItem(WEB_SESSION_MARK_KEY)
    if (had) return had
    const made = Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, '0')).join('')
    sessionStorage.setItem(WEB_SESSION_MARK_KEY, made)
    return made
  } catch {
    return null
  }
}

/**
 * True when the SPA also sends cookie credentials (`credentials: include`
 * + `X-K2-Client: web`). Desktop is false.
 *
 * Note: we still attach `?token=` from memory on web when a token is known.
 * That dual-auth path keeps the portal working against daemons that predate
 * cookie Set-Cookie (e.g. installed 0.40.52) while cookie-capable daemons
 * accept either source. Production edge still prefers cookies once the
 * daemon is current; query token is the transition fallback.
 */
export function useWebCookieAuth(): boolean {
  return isWebClient()
}

/**
 * Merge `X-K2-Client: web` + `credentials: 'include'` onto a RequestInit
 * for same-origin daemon fetches. Desktop returns `init` unchanged so
 * existing call sites stay byte-identical.
 */
export function withDaemonFetch(init: RequestInit = {}): RequestInit {
  if (!isWebClient()) return init
  const headers = new Headers(init.headers as HeadersInit | undefined)
  headers.set(K2_WEB_CLIENT_HEADER, K2_WEB_CLIENT_VALUE)
  return {
    ...init,
    headers,
    credentials: 'include',
  }
}

/**
 * Append `token=<token>` when a bearer is available (desktop always;
 * hosted web as dual-auth fallback for pre-cookie daemons). Cookie is
 * still sent separately via {@link withDaemonFetch}.
 */
export function withCliTokenQuery(url: string, token: string): string {
  if (!token) return url
  // Avoid double-append if a caller already put token in the URL.
  if (/[?&]token=/.test(url)) return url
  const sep = url.includes('?') ? '&' : '?'
  return `${url}${sep}token=${encodeURIComponent(token)}`
}

/**
 * Build `/cli/<route>?…` query params. Includes `token` whenever a
 * non-empty bearer is provided (desktop + web dual-auth).
 */
export function cliSearchParams(
  token: string,
  params?: Record<string, string | number | boolean | undefined | null>,
): URLSearchParams {
  const search = new URLSearchParams()
  if (params) {
    for (const [k, v] of Object.entries(params)) {
      if (v !== undefined && v !== null) search.set(k, String(v))
    }
  }
  if (token) {
    search.set('token', token)
  }
  return search
}

/**
 * Best-effort `POST /cli/auth/logout` for the hosted web client:
 * clears the HttpOnly `k2_session` cookie server-side and drops the
 * tab-session bearer. Desktop is a no-op (uses keychain forget paths).
 *
 * Names the page's own session (`session`), which the server takes before
 * the cookie: the browser has one cookie for all its tabs, and it may be
 * another tab's sign-in. The page forgets its session before anything is
 * sent, so a slow answer never takes a newer sign-in's away. A page with no
 * session of its own signs out the cookie's.
 *
 * Always sends CSRF header + credentials include (cookie-only logout is
 * a mutating POST that the daemon CSRF-gates).
 */
export async function logoutWebSession(httpBase?: string, session: string = readWebSessionToken()): Promise<void> {
  if (!isWebClient()) return
  persistWebSessionToken('')
  const base =
    httpBase && httpBase.length > 0
      ? httpBase.replace(/\/$/, '')
      : typeof window !== 'undefined'
        ? window.location.origin
        : ''
  if (!base) return
  try {
    await fetch(
      `${base}/cli/auth/logout`,
      withDaemonFetch({
        method: 'POST',
        headers: { 'Content-Type': 'application/json', ...(session ? { Authorization: `Bearer ${session}` } : {}) },
        body: '{}',
      }),
    )
  } catch {
    /* network blip: the page has forgotten its session all the same */
  }
}

/** What the server said to "Sign out" (`endWebSession`). */
export type WebSignOutAnswer = 'ended' | 'refused' | 'no-answer'

/** How long "Sign out" waits for the server before it says so. */
export const WEB_SIGN_OUT_WAIT_MS = 10_000

/**
 * "Sign out" in the hosted web client: asks the server to end the page's own
 * session (`session`, named in the header before the cookie, as
 * {@link logoutWebSession} does) and says what it answered. Forgets nothing:
 * the caller does that after `'ended'`, and only if the tab still holds the
 * same session.
 *
 * - `'ended'`: a 2xx, and a 401 too (the server doesn't know the session any
 *   more, so it has ended: a second try after a first that did arrive).
 * - `'refused'`: any other answer.
 * - `'no-answer'`: a network error, or nothing within `waitMs`. Nobody knows
 *   then; the question goes on, and an answer that comes later is handed to
 *   `onLate` (a late yes still ends the session).
 *
 * Desktop: `'refused'`, at once (it has no such item).
 */
export async function endWebSession(
  session: string,
  opts: { httpBase?: string; waitMs?: number; onLate?: (answer: WebSignOutAnswer) => void } = {},
): Promise<WebSignOutAnswer> {
  if (!isWebClient()) return 'refused'
  const base =
    opts.httpBase && opts.httpBase.length > 0
      ? opts.httpBase.replace(/\/$/, '')
      : typeof window !== 'undefined'
        ? window.location.origin
        : ''
  const asked: Promise<WebSignOutAnswer> = fetch(
    `${base}/cli/auth/logout`,
    withDaemonFetch({
      method: 'POST',
      headers: { 'Content-Type': 'application/json', ...(session ? { Authorization: `Bearer ${session}` } : {}) },
      body: '{}',
    }),
  ).then(
    (res) => (res.ok || res.status === 401 ? 'ended' : 'refused'),
    () => 'no-answer',
  )
  let waited = false
  let timerId: ReturnType<typeof setTimeout> | undefined
  const timer = new Promise<WebSignOutAnswer>((resolve) => {
    timerId = setTimeout(() => {
      waited = true
      resolve('no-answer')
    }, opts.waitMs ?? WEB_SIGN_OUT_WAIT_MS)
  })
  const first = await Promise.race([asked, timer])
  if (!waited) clearTimeout(timerId)
  if (waited && opts.onLate) void asked.then((late) => late !== 'no-answer' && opts.onLate?.(late))
  return first
}

/** After `'ended'`: the tab forgets `session`, but only if the page still
 *  holds it (`held`: what the caller asked about, read again; this tab's copy
 *  by default). A different session, signed in meanwhile, is never taken
 *  away. True when it was still held. */
export function forgetWebSessionIfHeld(session: string, held: string = readWebSessionToken()): boolean {
  if (held !== session) return false
  persistWebSessionToken('')
  return true
}
