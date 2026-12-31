import { WHY_STOPPED } from '@/lib/sign-in-words'

/** Said when a save finds that the server hasn't named the login yet. */
export const STASH_NOBODY_MESSAGE = WHY_STOPPED.unsure

/** What a person reads when a save failed. */
export function stashFailed(err: unknown): string {
  const why = err instanceof Error ? err.message : String(err)
  return `Couldn't stash: ${why}. Your draft is still here.${why === STASH_NOBODY_MESSAGE ? ' Try again in a moment.' : ''}`
}
