// Why something was broken off when it isn't known, or not true any more, that
// whoever began it is signed in there. One place for the words of every page.
// Said is only what is certain: `unsure` is true in every case.

export type WhyStopped = 'nobody' | 'someone' | 'unsure'

/** After a page's own beginning: "Couldn’t save it: ". */
export const WHY_STOPPED: Record<WhyStopped, string> = {
  nobody: 'you’re not signed in',
  someone: 'someone else is signed in now',
  unsure: 'your sign-in couldn’t be confirmed',
}
const FIRST: Record<WhyStopped, string> = { nobody: 'sign in', someone: 'sign in as yourself', unsure: '' }
const capital = (s: string): string => s.charAt(0).toUpperCase() + s.slice(1)

export interface Stopped {
  why: WhyStopped
  /** Something that changes the server may have left by then. */
  maybeDone: boolean
}

/** Reason and next step. `again`: what the person does next, "try again". */
export function stoppedWords({ why, maybeDone }: Stopped, again = 'try again'): string {
  const first = FIRST[why]
  if (maybeDone) return `${WHY_STOPPED[why]}. It may have gone through all the same: ${first ? `${first} and ` : ''}look before you ${again}.`
  return `${WHY_STOPPED[why]}. ${first ? `${capital(first)}, then ${again}.` : `${capital(again)}. If it stays, sign in again.`}`
}

/** The same as a sentence of its own. */
export const stoppedSentence = (s: Stopped): string => capital(stoppedWords(s))

/** A reason that has no words for a person: the full one is in the console. */
export const UNEXPECTED = 'something unexpected went wrong'

/** A pairing code the server doesn't take any more. Here the login itself was
 *  changed (its password, or turned off, or removed): no question of who is
 *  signed in. */
export const CODE_VOID = 'a newer code replaced it, or this login’s password or access was changed'
