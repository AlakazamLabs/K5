// A request that builds its own URL (outside lib/daemon-cli.ts) belongs to the
// login it was begun by. It is made inside `run`, which is the only way to a
// scope for its key: after another sign-in, or on another server, nothing more
// leaves, on no further try; and what comes back then (an answer, a refusal, a
// broken line) is nobody's here and isn't handed on.
//
// By lib/author.ts: the same person signed in again, or a renewed key, goes on.

import { knownWindowHostCreds, type DaemonWsAvailable } from '@/kessel/daemon-ws'
import type { ServerScope } from '@/kessel/server-scope'
import { authorOf } from '@/lib/author'
import { within } from '@/lib/editor/save-model/within'
import { hasOnlyCookie } from '@/lib/login-id'
import { loadWhoami } from '@/lib/shared-whoami'
import { stoppedSentence, type Stopped } from '@/lib/sign-in-words'

/** Whoever began it isn't signed in here any more: somebody else is, or nobody,
 *  or the server doesn't say. */
export class LoginChangedError extends Error {
  constructor(readonly stopped: Stopped) {
    super(stoppedSentence(stopped))
    this.name = 'LoginChangedError'
  }
}
export const isLoginChanged = (err: unknown): err is LoginChangedError => err instanceof LoginChangedError

export interface BegunBy {
  /** `work` with this login's own scope: for the key of every request and every
   *  try in it, and for all steps that are one person's. Throws
   *  `LoginChangedError` instead of any outcome once the login isn't here.
   *  `reads`: it changes nothing on the server, and the error's words say so. */
  run: <T>(work: (own: ServerScope) => Promise<T>, reads?: 'reads') => Promise<T>
  /** Another login or another server is here by now, as far as is known. */
  other: () => boolean
  /** For a page that is going away and can't wait: the window's key, if this
   *  login is known to be here. */
  now: () => DaemonWsAvailable | null
}

/** How long an outcome waits for the server to say who is signed in. */
const ASK_MS = 10_000

export function begunBy(scope: ServerScope): BegunBy {
  const author = authorOf(scope)
  const stillHere = async (left: () => boolean): Promise<void> => {
    if (author.here() === 'unknown' && scope.connectHost?.()?.token && !hasOnlyCookie(scope)) await within(loadWhoami(scope).catch(() => null), ASK_MS)
    if (author.here() !== 'same') throw new LoginChangedError({ why: author.why(), maybeDone: left() })
  }
  return {
    run: async (work, reads) => {
      // Nothing leaves without its key.
      let left = false
      const creds: ServerScope['creds'] = async (how) => {
        const key = await author.scope.creds(how)
        left = true
        return key
      }
      try {
        return await work(Object.create(author.scope, { creds: { value: creds, enumerable: true } }) as ServerScope)
      } finally {
        // Its throw takes the place of the result, and of an error too.
        await stillHere(() => left && reads === undefined)
      }
    },
    other: () => author.here() === 'other' || author.here() === 'away',
    now: () => (scope.isPrimary && author.here() === 'same' ? knownWindowHostCreds() : null),
  }
}
