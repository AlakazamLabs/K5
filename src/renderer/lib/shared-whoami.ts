// One `GET /cli/auth/whoami` per server login, shared
// (research-remote-thread-load-v1 Fix 1, item E). Opening a remote Thread
// asked it twice (the Thread's viewer and the clone-proposals banner), each
// a full tunnel round trip in the same 4-slot queue as the Thread read.
//
// The answer is the server's (who this login is and its role); it is only
// remembered here for a short window, never stored. Keyed by the scope's
// connection and its saved login token, so a re-login, a sign-out or a
// server switch asks again. A failure is not remembered.

import { daemonCliGet } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'
import { noteLogin, sessionOf } from '@/lib/login-id'

/** `GET /cli/auth/whoami`'s answer (fields a caller reads). */
export interface WhoamiAnswer {
  owner?: unknown
  username?: unknown
  role?: unknown
  [k: string]: unknown
}

/** How long one answer is reused. */
export const WHOAMI_TTL_MS = 5 * 60_000
/** How long the server has to answer. */
export const WHOAMI_MS = 10_000

const memo = new Map<string, { at: number; value: WhoamiAnswer }>()
const inflight = new Map<string, Promise<WhoamiAnswer>>()

function keyOf(scope: ServerScope): string {
  let login = ''
  try {
    const host = scope.connectHost()
    login = host ? `${host.username ?? ''}:${host.token ?? ''}` : ''
  } catch {
    login = ''
  }
  return `${scope.connectionKey}|${login}`
}

/** The session changed before the question left: it wasn't sent. */
export class AnotherSession extends Error {}

/** `scope` for a question about the session that is there now: it leaves with
 *  that session's own token, or not at all. A request takes its token only when
 *  it leaves, after waiting for a free connection, and again on every try.
 *  Writes wait for its answer (lib/author.ts) and other requests can hold every
 *  connection meanwhile, so it has room beside them. It never waits for the
 *  question itself, whoever's scope it is asked through. */
export function askingAsNow(scope: ServerScope): ServerScope {
  const host = scope.connectHost?.() ?? null
  if (!host) return scope
  const { token } = host
  const creds: ServerScope['creds'] = async (how) => {
    const key = await scope.creds(how)
    if (key.token !== token) throw new AnotherSession('another session is here by now: not asked')
    return key
  }
  return Object.create(scope, { creds: { value: creds, enumerable: true }, urgent: { value: true, enumerable: true }, askWho: { value: undefined } }) as ServerScope
}

/** An answer, and the token of the session it is about. */
export interface WhoamiOf {
  who: WhoamiAnswer
  token: string
}
const TRIES = 3

/** As `loadWhoami`, with whose answer it is: another session's than the one that
 *  was there when it was asked, if that one is gone. */
export async function loadWhoamiOf(scope: ServerScope, now: () => number = Date.now): Promise<WhoamiOf> {
  for (let left = TRIES; ; left--) {
    const token = scope.connectHost?.()?.token ?? ''
    try {
      return { who: await ask(scope, now), token }
    } catch (err) {
      // Signed out meanwhile: there is nobody to ask about, nor for a browser's cookie to stand in.
      if (!(err instanceof AnotherSession) || left <= 1 || sessionOf(scope) === null) throw err
    }
  }
}

/** This login's whoami on `scope`'s server: one request per login per
 *  {@link WHOAMI_TTL_MS}, callers in the same window share it. Throws what
 *  the request threw (nothing is remembered then). */
export const loadWhoami = async (scope: ServerScope, now: () => number = Date.now): Promise<WhoamiAnswer> => (await loadWhoamiOf(scope, now)).who

const fresh = async (scope: ServerScope): Promise<WhoamiAnswer> => {
  const value = await daemonCliGet<WhoamiAnswer>(askingAsNow(scope), 'auth/whoami', undefined, { timeoutMs: WHOAMI_MS })
  return value && typeof value === 'object' ? value : ({} as WhoamiAnswer)
}

function ask(scope: ServerScope, now: () => number): Promise<WhoamiAnswer> {
  if (sessionOf(scope) === null) return fresh(scope)
  const key = keyOf(scope)
  const hit = memo.get(key)
  if (hit && now() - hit.at < WHOAMI_TTL_MS) return Promise.resolve(hit.value)
  const running = inflight.get(key)
  if (running) return running
  const session = sessionOf(scope)
  const host = scope.connectHost?.() ?? null
  const p = fresh(scope)
    .then((v) => {
      memo.set(key, { at: now(), value: v })
      noteLogin(session, host, v)
      return v
    })
    .finally(() => {
      inflight.delete(key)
    })
  inflight.set(key, p)
  return p
}

/** Forget every remembered answer (sign-out, a server removed). */
export function forgetWhoami(): void {
  memo.clear()
}

/** Tests: forget everything. */
export function resetSharedWhoamiForTests(): void {
  memo.clear()
  inflight.clear()
}
