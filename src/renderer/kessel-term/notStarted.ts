// What a terminal says when whoever opened it isn't known to be signed in there
// any more.

import { isLoginChanged } from '@/lib/begun-by'
import { stoppedWords, WHY_STOPPED } from '@/lib/sign-in-words'

/** `left`: the start went out, so the server may have done it. */
export function notStarted(err: unknown, left: boolean, server: string): string {
  const why = isLoginChanged(err) ? err.stopped.why : 'unsure'
  if (left) return `Couldn’t start it: ${stoppedWords({ why, maybeDone: true }, 'start it again')}`
  if (why === 'nobody') return `Not started: ${WHY_STOPPED.nobody} to ${server}. Sign in, then start it again.`
  return `Not started: ${stoppedWords({ why, maybeDone: false }, 'start it again')}`
}
