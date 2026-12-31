// Writes that got no answer: they may have landed all the same, and then the
// file holds the writer's own text, no other save. Only for that same person: to
// the next one signed in there it is another's save, like any.

import { authorOf, samePerson, type Author } from '@/lib/author'
import type { ServerScope } from '@/kessel/server-scope'

export interface Unanswered<T> {
  /** Those of the person `by`, the latest last. */
  of: (key: string, by: Author) => T[]
  add: (key: string, what: T, by: Author) => void
  /** `by` got an answer: none of theirs is left there. */
  answered: (key: string, by: Author) => void
}

/** Whoever writes through `scope` now: asked as the write leaves, when it is
 *  settled whose key it carries. */
export const writerOf = (scope: ServerScope): Author => authorOf(scope)

export function unansweredWrites<T>(): Unanswered<T> {
  const all = new Map<string, Array<{ what: T; by: Author }>>()
  // Not known whether it is the same person: not theirs.
  const split = (key: string, by: Author, theirs: boolean) => (all.get(key) ?? []).filter((u) => samePerson(u.by, by) === theirs)
  return {
    of: (key, by) => split(key, by, true).map((u) => u.what),
    add: (key, what, by) => void all.set(key, [...(all.get(key) ?? []), { what, by }]),
    answered: (key, by) => {
      const others = split(key, by, false)
      if (others.length > 0) all.set(key, others)
      else all.delete(key)
    },
  }
}
