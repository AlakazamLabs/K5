// Where a message box's unsent text (and its waiting files) is kept, and whose
// it is: the key names the login on that server (lib/sign-in-here.ts). On this
// computer's own server it is its owner's, and the key names nobody.
//
//   - `unsentKey`: in localStorage (the agents' and terminals' boxes);
//   - `typedKey`: in this window's memory (a ticket's, a project chat's, Home
//     chat's, Zen's; lib/composer-drafts.ts).
//
// What is kept without a login (the server named none for that sign-in) can be
// anybody's: it stays, a box says that it is there
// (`nobodysWords`), and nobody is shown it.

import { scopedKey, type ServerScope } from '@/kessel/server-scope'
import { hostScopedKey } from '@/lib/host-scoped-storage'
import { nameIsOf, nameLoginNow } from '@/lib/login-id'
import { signInOf, type SignIn } from '@/lib/sign-in-here'

type Scope = Pick<ServerScope, 'hostKey' | 'isRemote' | 'connectHost'>

const DRAFT = 'k2:composer:draft:'
const personPart = (login: string): string => `as:${encodeURIComponent(login)}:`
const markPart = (mark: string): string => `in:${mark}:`
const sessionPart = (s: SignIn): string => markPart(s.mark)
const partOf = (s: SignIn): string => (s.login === null ? sessionPart(s) : personPart(s.login))

/** Where a key's words went once the server said whose they are: from -> to. */
const moved = new Map<string, string>()

/** The key those words have by now: `key`, unless its login was named since. */
export function keyByNow(key: string): string {
  for (const [from, to] of moved) if (key.startsWith(from)) return keyByNow(to + key.slice(from.length))
  return key
}

/** What this login's words may be kept under besides its id: its sign-ins'
 *  marks, and the name a server gave before it said ids, if that name was never
 *  another's (lib/login-id.ts). */
function partsBefore(scope: Scope, s: SignIn): string[] {
  if (s.login === null) return []
  const name = nameLoginNow(scope)
  return [...s.marks.map(markPart), ...(name !== null && name !== s.login && nameIsOf(scope.hostKey, name, s.login) ? [personPart(name)] : [])]
}

/** The key of the box of `owner` (an agent or a session) in localStorage. */
export function unsentKey(scope: ServerScope, owner: string): string {
  const s = signInOf(scope)
  if (!s) return scopedKey(scope, `${DRAFT}${owner}`)
  const mine = scopedKey(scope, `${DRAFT}${partOf(s)}`)
  for (const part of partsBefore(scope, s)) moveStored(scopedKey(scope, `${DRAFT}${part}`), mine)
  return mine + owner
}

/** Where a box in memory keeps its words: `id`, and whose they are. */
export function typedKey(scope: Scope, id: string): string {
  const s = signInOf(scope)
  if (!s) return id
  const mine = `${scope.hostKey}|${partOf(s)}`
  for (const part of partsBefore(scope, s)) {
    const from = `${scope.hostKey}|${part}`
    moved.set(from, mine)
    for (const m of inMemory) m.move(from, mine)
  }
  return mine + id
}

const isList = (key: string): boolean => key.endsWith(':files')
const isCaret = (key: string, value: string): boolean => key.endsWith(':caret') && value.startsWith('{"start":')

/** Two of one box: the later one below. */
export const together = (had: string, more: string): string => (had === more ? had : `${had}\n\n${more}`)

/** A box shows `draft`, of which `saved` was kept, when words of the same
 *  person turn out to have waited there: `stored` is all of it now. */
export function withWaiting(stored: string, saved: string, draft: string): string {
  if (stored === saved) return draft
  const waited = saved && stored.endsWith(`\n\n${saved}`) ? stored.slice(0, -saved.length - 2) : stored
  return draft && waited !== draft ? `${waited}\n\n${draft}` : waited
}

function moveStored(from: string, to: string): void {
  moved.set(from, to)
  try {
    for (const k of Object.keys(localStorage)) {
      if (!k.startsWith(from)) continue
      const words = localStorage.getItem(k) ?? ''
      const target = to + k.slice(from.length)
      const had = localStorage.getItem(target)
      // A caret belongs to one text: with two put together it says nothing.
      if (!isCaret(k, words)) {
        const both = had && isList(k) ? JSON.stringify([...(JSON.parse(had) as unknown[]), ...(JSON.parse(words) as unknown[])]) : had ? together(had, words) : words
        localStorage.setItem(target, both)
      }
      localStorage.removeItem(k)
    }
  } catch {
    /* storage disabled or full: what is there stays */
  }
}

/** Words that are in memory only, by `typedKey`. */
export interface InMemoryWords {
  /** The keys of boxes with something in them. */
  keys: () => string[]
  /** What is kept under keys that start with `from` goes to `to`. */
  move: (from: string, to: string) => void
}
const inMemory = new Set<InMemoryWords>()
export const alsoUnsent = (m: InMemoryWords): void => void inMemory.add(m)

export interface UnsentWords {
  /** Boxes with something in them that wasn't sent. */
  boxes: () => number
  /** Forget what this browser keeps of them. Works after the session ended. */
  clear: () => void
}

/** For "Sign out" in the web client: what whoever is signed in on `scope`'s
 *  server now would lose. In memory any server's goes with the page; in this
 *  browser's storage only this login's on this server. Another login's words
 *  are neither counted nor cleared. */
export function unsentWords(scope: Scope): UnsentWords {
  const s = signInOf(scope)
  const mine = hostScopedKey(scope.hostKey, `${DRAFT}${s ? partOf(s) : ''}`)
  const here = `${scope.hostKey}|`
  const mineInMemory = here + (s ? partOf(s) : '')
  const stored = (): string[] => {
    try {
      return Object.keys(localStorage).filter((k) => k.startsWith(mine))
    } catch {
      return [] // storage disabled: nothing is kept there
    }
  }
  return {
    boxes: () => {
      const typed = [...inMemory].flatMap((m) => m.keys()).filter((k) => k.startsWith(mineInMemory) || !k.startsWith(here))
      const kept = stored().filter((k) => {
        const v = (localStorage.getItem(k) ?? '').trim()
        return v !== '' && v !== '[]' && !isCaret(k, v)
      })
      return typed.length + new Set(kept.map((k) => k.replace(/:files$/, ''))).size
    },
    clear: () => {
      for (const k of stored()) localStorage.removeItem(k)
    },
  }
}

/** Which logins were told of them and said OK, by key. */
const TOLD_KEY = 'k2.unsentWords.nobodys.ok.v1'
/** The same until the app starts again, by login or, unknown, by sign-in. */
const toldHere = new Set<string>()

function told(): Record<string, string[]> {
  try {
    const kept = JSON.parse(localStorage.getItem(TOLD_KEY) ?? '{}') as unknown
    return kept && typeof kept === 'object' && !Array.isArray(kept) ? (kept as Record<string, string[]>) : {}
  } catch {
    return {}
  }
}

/** The keys of words kept for these boxes that name no login. */
export function nobodysWords(scope: ServerScope, owners: readonly string[]): string[] {
  const s = signInOf(scope)
  if (!s) return []
  const from = scopedKey(scope, DRAFT)
  try {
    const ok = told()
    return Object.keys(localStorage).filter((k) => {
      if (!k.startsWith(from) || k.startsWith(from + sessionPart(s))) return false
      const box = k.slice(from.length).replace(/^in:[^:]*:/, '').replace(/:files$/, '')
      if (!owners.includes(box) || toldHere.has(`${s.login ?? s.mark}\n${k}`) || (s.login !== null && ok[k]?.includes(s.login))) return false
      const words = (localStorage.getItem(k) ?? '').trim()
      return words !== '' && words !== '[]'
    })
  } catch {
    return [] // storage disabled: nothing is kept there
  }
}

/** This login has read that they are there. */
export function nobodysWordsRead(scope: ServerScope, keys: readonly string[]): void {
  const s = signInOf(scope)
  if (!s) return
  for (const k of keys) toldHere.add(`${s.login ?? s.mark}\n${k}`)
  if (s.login === null) return
  try {
    const ok = told()
    for (const k of keys) ok[k] = [...new Set([...(ok[k] ?? []), s.login])]
    localStorage.setItem(TOLD_KEY, JSON.stringify(ok))
  } catch {
    /* storage full: it is told again after a restart */
  }
}

/** Tests: a new start. */
export function resetUnsentWordsForTests(): void {
  toldHere.clear()
  moved.clear()
}
