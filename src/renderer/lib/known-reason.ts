// Why something couldn't be saved, in words of ours. On its own, so that what
// only needs the words doesn't load the editors' store with them.

import { NotTheAuthorError } from '@/lib/author'
import { PRODUCT_NAME } from '@/lib/brand'
import { WHY_STOPPED } from '@/lib/sign-in-words'

/** Null: another reason, that has no words for a person. */
export function knownReason(err: unknown): string | null {
  if (err instanceof NotTheAuthorError) return WHY_STOPPED[err.why]
  const m = (err instanceof Error ? err.message : String(err ?? '')).toLowerCase()
  if (/no space left|enospc|disk full|quota/.test(m)) return 'the drive is full'
  if (/read-only file system|erofs/.test(m)) return 'the drive is read-only'
  if (/permission denied|eacces|eperm|not permitted/.test(m)) return `${PRODUCT_NAME} isn’t allowed to write it`
  if (/timed? ?out|no answer from the server/.test(m)) return 'the server didn’t answer'
  if (/failed to fetch|network|econnrefused|offline|load failed/.test(m)) return 'the server can’t be reached'
  return null
}
