// The one gate for AUTOMATIC sign-ins with a saved password.
//
// A server locks a login after a few wrong passwords, and every try counts,
// automatic or not. When a session ends (an owner reset the password, or it
// expired) many callers notice at once: the window's own requests, Home's
// pulls from several agents, other windows. Each used to be able to sign in
// again with the saved (maybe now wrong) password, and three of them lock
// the account before the person has typed anything.
//
// So every automatic sign-in goes through `autoSignIn`:
//   - one at a time per server: callers that arrive while one is in flight
//     wait for that same answer (keyed by the server's host key);
//   - across windows, the coordinator's lease and budget (host-login-coord):
//     one window posts, at most one automatic sign-in per server per 5 min;
//   - after one fails, no more automatic tries to that server until the
//     person signs in by hand: a wrong password, a must-change answer, a
//     lock (423), a rate limit (429), or no usable answer at all each leave
//     a block, and only a sign-in that lands clears it. A lock or limit
//     says how long to wait; after the wait it still makes no try.
//
// A person's own click never comes through here: they may always try.
import type { ConnectHost, LoginResult } from '@/stores/connect-host'
import { loginToHost, resolvePassword } from '@/stores/connect-host'
import { homeHostKey } from '@/lib/host-key'
import { loginCoordinator, type OpenSignInKind } from '@/lib/host-login-coord'
import { authNoteFor } from '@/lib/host-pool'
import { onLoginLanded, asSilentLogin } from '@/lib/connect-host-hooks'

/** No automatic try was made. `reason` is what to show (may be empty). */
export interface AutoSignInSkipped {
  ok: false
  kind: 'skipped'
  why: 'blocked' | 'lease-held' | 'budget'
  reason: string
}

export type AutoSignInResult = LoginResult | AutoSignInSkipped

/** `who`: which saved entry signs in, and under which name. */
const inflight = new Map<string, { who: string; result: Promise<AutoSignInResult> }>()
const whoOf = (host: ConnectHost): string => `${host.id}\n${(host.username ?? '').trim().toLowerCase()}`
/** Renewals under way that somebody's click waits for as well (`pickHost`). A
 *  sign-in card says for itself what it waits for (`signInBy`). */
const claimed = new Set<string>()

function label(host: ConnectHost): string {
  return host.label || host.hostname
}

/** The block a finished automatic try leaves, if any. */
function blockAfter(key: string, result: LoginResult): void {
  if (result.ok) {
    if (result.mustChangePassword) loginCoordinator.setBlock(key, 'must-change')
    return
  }
  switch (result.kind) {
    case 'replaced':
      return
    case 'auth':
    case 'not-found':
      loginCoordinator.setBlock(key, 'refused')
      return
    case 'throttled':
      // A lock (423) or a rate limit (429): says how long to wait, and no
      // automatic try follows even after it (the person's click may).
      loginCoordinator.setBlock(key, 'throttled', Date.now() + (result.retryAfterSec ?? 300) * 1000)
      return
    default:
      loginCoordinator.setBlock(key, 'failed')
  }
}

async function run(
  key: string,
  host: ConnectHost,
  password: string,
  opts: { revival?: boolean; from?: string; leased?: boolean; forOpen?: OpenSignInKind },
): Promise<AutoSignInResult> {
  const block = opts.forOpen && loginCoordinator.blockForOpen ? loginCoordinator.blockForOpen(key, opts.forOpen) : loginCoordinator.block(key)
  if (block) {
    return { ok: false, kind: 'skipped', why: 'blocked', reason: authNoteFor(block, label(host), Date.now()) ?? '' }
  }
  if (!opts.leased) {
    const begin = await loginCoordinator.tryBegin(key)
    if (!begin.ok) {
      if (begin.why === 'blocked') {
        return {
          ok: false,
          kind: 'skipped',
          why: 'blocked',
          reason: authNoteFor(begin.block, label(host), Date.now()) ?? '',
        }
      }
      return { ok: false, kind: 'skipped', why: begin.why === 'lease-held' ? 'lease-held' : 'budget', reason: '' }
    }
  }
  try {
    // A revival is this saved login signing in again by itself: the pool
    // keeps what it knew for the same person (connect-host-hooks).
    const result = opts.revival
      ? await asSilentLogin(key, () => loginToHost(host, password, undefined, {
          revival: true,
          from: opts.from,
          // Signed out here, or removed there, meanwhile: that stands.
          unwanted: () => ['signed-out', 'kicked'].includes(loginCoordinator.block(key)?.reason ?? ''),
          claimed: () => claimed.has(key),
        }))
      : await loginToHost(host, password, undefined, { revival: opts.revival })
    blockAfter(key, result)
    return result
  } finally {
    if (!opts.leased) loginCoordinator.end(key)
  }
}

/**
 * One automatic sign-in to `host` with its saved `password`, or the reason
 * none was made. `from`: the session a revival goes on from. `leased`: the
 * caller already holds the coordinator's lease and spent the budget (the
 * connection pool).
 */
export function autoSignIn(
  host: ConnectHost,
  password: string,
  opts: { revival?: boolean; from?: string; leased?: boolean; forOpen?: OpenSignInKind } = {},
): Promise<AutoSignInResult> {
  const key = homeHostKey(host)
  const existing = inflight.get(key)
  if (existing) {
    // Another login's answer is not this one's: it comes after.
    if (existing.who !== whoOf(host)) {
      const then = (): Promise<AutoSignInResult> => autoSignIn(host, password, opts)
      return existing.result.then(then, then)
    }
    if (!opts.revival) claimed.add(key)
    return existing.result
  }
  const p = run(key, host, password, opts).finally(() => {
    inflight.delete(key)
    claimed.delete(key)
  })
  inflight.set(key, { who: whoOf(host), result: p })
  return p
}

/** This login's automatic sign-in that is under way, or null. */
export function autoSignInUnderWay(host: ConnectHost): Promise<AutoSignInResult> | null {
  const existing = inflight.get(homeHostKey(host))
  return existing?.who === whoOf(host) ? existing.result : null
}

// A sign-in that lands (by hand, or a full session after a new password)
// opens the gate again. The connection pool's session sync does the same
// when it is loaded; this keeps it true where it isn't.
onLoginLanded((event) => {
  if (!event.mustChangePassword) loginCoordinator.clearBlock(homeHostKey(event.host))
})

/**
 * The saved password for an automatic try, or null. Every automatic path
 * reads it here, never straight from the keychain: once the server has
 * refused it (or answered must-change, a lock, a limit, no answer), it is
 * not even read again, so nothing can hold or re-send it until the person
 * signs in by hand.
 */
export async function savedPasswordFor(host: ConnectHost, forOpen?: OpenSignInKind): Promise<string | null> {
  const key = homeHostKey(host)
  // A sign-in for a room opened on screen reads only past the blocks that
  // stand for it (a person's click passes a 'failed' one).
  const stands = forOpen && loginCoordinator.blockForOpen ? loginCoordinator.blockForOpen(key, forOpen) : loginCoordinator.block(key)
  if (stands) return null
  return resolvePassword(host.id)
}

/** What the blocked server's note says, or null when it isn't blocked. */
export function blockedNote(host: ConnectHost): string | null {
  const block = loginCoordinator.block(homeHostKey(host))
  return block ? authNoteFor(block, label(host), Date.now()) : null
}

/** Offer "Forget saved password"? Only after the server refused the saved
 *  password or wants a new one, and only when one is saved. */
export async function canForgetSaved(host: ConnectHost): Promise<boolean> {
  const reason = loginCoordinator.block(homeHostKey(host))?.reason
  if (reason !== 'refused' && reason !== 'must-change') return false
  return (await resolvePassword(host.id)) !== null
}

/** Test-only: forget in-flight tries. */
export function __resetAutoSignInForTests(): void {
  inflight.clear()
  claimed.clear()
}
