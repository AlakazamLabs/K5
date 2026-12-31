// Prompts in a browser's list that is no login's own. They name no login by
// its id, only a label from the server (`source.user`), so they are
// offered to somebody only where nothing speaks for anybody else: every row of
// that list, deleted ones too, was labelled with one name, on this server, and
// it is the name the server gives whoever is signed in now. Anything else, or
// a row that can't be read: they are nobody's (stores/prompt-stash.ts).

import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { loginSaid, nameIsOf, nameSaid, OWNER_LOGIN, sessionOf } from '@/lib/login-id'
import { askingAsNow } from '@/lib/shared-whoami'
import { fetchNotifyPrefs } from '@/components/Settings/sections/notify-api'
import { readRawStashRows, readStashBlob, writeStash, type StashBlobRow } from './idb'
import { coerceStashRecord, liveNewestFirst, STASH_CAP, type StashRecord } from './record'

/** The one name on all of `rows`, all written on `hostKey`; null: there is none. */
function oneName(rows: readonly StashRecord[], hostKey: string): string | null {
  const names = new Set(rows.map((r) => (r.source.server_id === hostKey ? (r.source.user ?? '').trim().toLowerCase() : '')))
  const [name] = names
  return names.size === 1 && name && name !== OWNER_LOGIN ? name : null
}

/** Only unambiguous when at most one login is linked to the owner. */
async function onlyTheirName(scope: ServerScope, name: string): Promise<boolean> {
  // Asked each time, of the one route that says it. No answer: nobody's.
  const me = await fetchNotifyPrefs(askingAsNow(scope)).catch(() => null)
  if (!me?.principal) return false
  const names = me.principal === OWNER_LOGIN ? me.aliases : [me.principal]
  return names.length === 1 && names[0].trim().toLowerCase() === name
}

export interface FromBefore {
  /** Some are there. */
  any: boolean
  /** Those that whoever is signed in now may be offered, newest first. */
  mine: StashRecord[]
}

export async function promptsFromBefore(): Promise<FromBefore> {
  const raw = await readRawStashRows()
  const rows = raw.map(coerceStashRecord).filter((r): r is StashRecord => r !== null)
  const live = liveNewestFirst(rows)
  const scope = primaryScope()
  const session = sessionOf(scope)
  const [name, login, said] = [oneName(rows, scope.hostKey), loginSaid(scope), nameSaid(session)]
  const theirs = rows.length === raw.length && name !== null && login !== null && login !== OWNER_LOGIN && said === `name:${name}` && nameIsOf(scope.hostKey, said, login)
  const mine = theirs && live.length > 0 && (await onlyTheirName(scope, name)) && sessionOf(scope) === session ? live : []
  return { any: live.length > 0 || rows.length < raw.length, mine }
}

/** Moves them into `who`'s own list, as many as it has room for. They leave the
 *  old one only once they are in the new one; done twice, each is there once. */
export async function movePromptsFromBefore(mine: readonly StashRecord[], own: readonly StashRecord[], who: string): Promise<{ added: number; left: number }> {
  const had = new Set(own.map((r) => r.id))
  const room = Math.max(0, STASH_CAP - liveNewestFirst(own).length)
  const add = mine.filter((r) => !had.has(r.id)).slice(0, room)
  const files = await Promise.all(add.flatMap((r) => r.attachments).map((a) => readStashBlob(a.id)))
  await writeStash({ put: add, putBlobs: files.filter((f): f is StashBlobRow => f !== null) }, who)
  const gone = mine.filter((r) => had.has(r.id) || add.includes(r))
  await writeStash({ deleteRecords: gone.map((r) => r.id), deleteBlobs: gone.flatMap((r) => r.attachments.map((a) => a.id)) })
  return { added: add.length, left: mine.length - gone.length }
}
