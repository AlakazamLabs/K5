// Thread notice groups (0.47.7; the same rules as
// the Companion app's `src/zen/noticeGroups.ts`): runs of 3 or more K2
// notices of the same family fold into one row, "4 jobs added by this
// workspace’s agent: collect-stats, backup-db, sync-prices and rotate-logs".
// Pure: what folds, and the group's words. A view of the loaded list only:
// nothing here is saved, and the daemon never hears of a group.
//
//   - A family comes from THE family table (`NOTICE_FAMILIES`): the short
//     list of `systemNotice.code`s that may fold, each matched whole. Any
//     other code stands alone and breaks a run: failures and security
//     notices (some are posted as info), and every code a newer server adds,
//     until someone decides.
//   - Never folded either, whatever the code: a kind other than info (one
//     this app doesn't know included), a notice with actions, one that
//     mentions the viewer.
//   - Any person's or agent's message between notices breaks the run. Who
//     made the change doesn't: a group whose members' actors differ (or
//     aren't known) drops "by …".
//   - The subject (the name the group lists) and the actor come from the
//     notice's `subject` and `actor` fields (0.46.19 servers); older
//     servers have only the words, so they are read from those then.
//
// The pane groups the loaded list first, then windows it by group (each
// group is one row of the render window), so a group is never split at the
// window's edge.

import type { OverlayThreadItem } from '@/components/SessionView/overlayThread'
import type { ThreadAuthor, ThreadViewer } from '@/lib/thread-viewer'
import { parseSystemNotice, type SystemNotice } from './systemNotice'

/** The fewest notices that fold. Two in a row stay as they are. */
export const MIN_GROUP = 3

/** The families that fold (the family table). */
export type NoticeFamily = 'job' | 'job-ran' | 'reminder' | 'heartbeat' | 'sidecar'

interface FamilyRow {
  /** Its codes, each with the verb a group of only that code reads ("N
   *  jobs added"); '' for a code with no verb of its own (a summary). */
  codes: Readonly<Record<string, string>>
  /** The noun the verb follows: "N jobs added". */
  noun: string
  /** Mixed verbs (or none): "N job changes". */
  mixed: string
}

/** THE family table (the Companion app uses the same): the only codes that
 *  may fold, matched whole, never by a prefix. A run folds only within one
 *  family, 3 or more in a row. List a code only when a person loses nothing
 *  by not seeing it at once: never a failure, a refusal, or a change to
 *  secrets or access. job.ran is its own family: a run of runs never mixes with
 *  a run of changes. */
export const NOTICE_FAMILIES: Readonly<Record<NoticeFamily, FamilyRow>> = {
  job: {
    codes: { 'job.added': 'added', 'job.changed': 'changed', 'job.removed': 'removed', 'job.changes_summary': '' },
    noun: 'jobs',
    mixed: 'job changes',
  },
  'job-ran': { codes: { 'job.ran': 'ran' }, noun: 'jobs', mixed: 'jobs ran' },
  reminder: { codes: { 'reminder.set': 'set', 'reminder.fired': 'fired' }, noun: 'reminders', mixed: 'reminder updates' },
  heartbeat: { codes: { 'heartbeat.changed.schedule': '', 'heartbeat.changed.enabled': '' }, noun: 'heartbeats', mixed: 'heartbeat changes' },
  sidecar: { codes: { 'sidecar.landed': 'landed', 'sidecar.retired': 'retired' }, noun: 'sidecars', mixed: 'sidecar changes' },
}

const FAMILY_ROWS = Object.entries(NOTICE_FAMILIES) as [NoticeFamily, FamilyRow][]
const has = (o: object, k: string): boolean => Object.prototype.hasOwnProperty.call(o, k)

/** A notice's family, or null when it never folds by its code. */
export function noticeFamily(code: string): NoticeFamily | null {
  const c = code.trim()
  for (const [fam, row] of FAMILY_ROWS) {
    if (has(row.codes, c)) return fam
  }
  return null
}

// ── Reading the words (older servers) ─────────────────────────────────

const BOLD = /\*\*(.+?)\*\*/
/** After the subject: a verb or two, "by", then who, up to the end of the
 *  clause (": ", ". ", "; ", ", " or the end of the line). */
const BY_ACTOR = /^(\s+[a-z0-9][\w-]*(?:\s+[a-z0-9][\w-]*){0,2}?)\s+by\s+(.+?)\s*(?=:\s|:$|\.\s|\.$|;\s|;$|,\s|$)/i

/** The straight apostrophe as the curly one (the group's words use ’). */
export function curly(s: string): string {
  return s.replace(/'/g, '’')
}

/** The first bold `**…**` in the words: the name a job notice carries. */
export function subjectFromWords(text: string): string | null {
  const m = BOLD.exec(text)
  const s = m ? m[1].trim() : ''
  return s || null
}

/** "by …" right after the subject, and where it sits in `text`. */
function actorMatch(text: string): { actor: string; start: number; end: number } | null {
  const b = BOLD.exec(text)
  if (!b) return null
  const from = b.index + b[0].length
  const rest = text.slice(from)
  const nl = rest.indexOf('\n')
  const line = nl >= 0 ? rest.slice(0, nl) : rest
  const m = BY_ACTOR.exec(line)
  if (!m) return null
  const actor = m[2].trim()
  if (!actor) return null
  // " by <actor>": from the end of the verb to the end of the clause.
  return { actor, start: from + m[1].length, end: from + m[0].length }
}

/** Who the words say made the change ("job **x** added by this
 *  workspace's agent: …" → "this workspace’s agent"), curly apostrophes;
 *  null when they don't say. */
export function actorFromWords(text: string): string | null {
  const m = actorMatch(text)
  return m ? curly(m.actor) : null
}

// ── Subject and actor ─────────────────────────────────────────────────

/** The name a group lists for a notice, as written. */
export function noticeSubject(n: SystemNotice): string | null {
  return n.subject?.trim() || subjectFromWords(n.text)
}

/** Who made the change: a key to compare members by, and what "by …"
 *  says. Null when unknown. */
export interface NoticeActorInfo {
  key: string
  words: string
}

export const OWN_AGENT_WORDS = 'this workspace’s agent'

/** The actor words: the owner token → "Owner"; a login → its
 *  username; the workspace's own agent → "this workspace’s agent", any
 *  other agent → its handle; anything else → its name or login. The field
 *  has no "own workspace" bit, so the notice's words decide that one (the
 *  daemon writes "this workspace's agent" for its own agent). */
function actorWordsFromField(a: ThreadAuthor, fromWords: string | null): string {
  const kind = a.kind.toLowerCase()
  if (kind === 'owner') return 'Owner'
  if (kind === 'user') return a.login
  if (kind === 'agent') return fromWords && fromWords.toLowerCase() === OWN_AGENT_WORDS ? OWN_AGENT_WORDS : a.login
  return a.name || a.login
}

export function noticeActor(n: SystemNotice): NoticeActorInfo | null {
  const fromWords = actorFromWords(n.text)
  if (n.actor) {
    // The field decides who and how it's worded; the words only say
    // whether an agent is this workspace's own.
    return { key: `${n.actor.kind.toLowerCase()}:${n.actor.login.toLowerCase()}`, words: actorWordsFromField(n.actor, fromWords) }
  }
  if (!fromWords) return null
  return { key: `words:${fromWords.toLowerCase()}`, words: fromWords }
}

// ── Mentions ──────────────────────────────────────────────────────────

const escapeRe = (s: string): string => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')

/** The names that are the viewer, for "mentions the viewer": their Connect
 *  login and the logins linked to the owner. Not the word "owner" (every
 *  owner token is "owner", and the words say "Owner" for who made a
 *  change, which is not a mention). */
export function noticeViewerNames(viewer: ThreadViewer | null): string[] {
  if (!viewer) return []
  const names = viewer.principal.trim().toLowerCase() === 'owner' ? [] : [viewer.principal]
  return [...names, ...viewer.aliases].map((n) => n.trim()).filter((n) => n.length > 0)
}

/** The viewer's login as a whole word in the words (no `mentions` field
 *  exists). Being the actor ("added by pat") is not a mention: that phrase
 *  is left out. */
export function mentionsViewer(n: SystemNotice, viewer: readonly string[]): boolean {
  const names = viewer.map((v) => v.trim()).filter((v) => v.length > 0)
  if (!names.length) return false
  // The actor field (0.46.19) says who made the change, in every family's
  // wording (a summary reads "changed N more times by X since …"): the
  // first "by X" is cut, and X anywhere else is a mention (`@X`, "tells X").
  // Without the field, the "by …" phrase right after the subject is cut.
  let text = n.text
  if (n.actor) {
    const who = [n.actor.name, n.actor.login].map((w) => w?.trim() ?? '').filter((w) => w.length > 0)
    if (who.length) text = text.replace(new RegExp(`\\bby\\s+(?:${who.map(escapeRe).join('|')})(?![\\w-]|\\.\\w)`, 'i'), '')
  } else {
    const by = actorMatch(text)
    if (by) text = text.slice(0, by.start) + text.slice(by.end)
  }
  return names.some((name) =>
    // Not inside a longer name or path: `pat-backup`, `job:pat.sh`.
    new RegExp(`(^|[^\\w.:/-])@?${escapeRe(name)}(?![\\w-]|\\.\\w)`, 'i').test(text),
  )
}

// ── Folding ───────────────────────────────────────────────────────────

/** A notice that can never be in a group, whatever its code (a run breaks on it). */
export function neverFolds(n: SystemNotice, viewer: readonly string[]): boolean {
  if (n.kind !== 'info' || n.unknownKind) return true
  if (n.actions.length > 0) return true
  return mentionsViewer(n, viewer)
}

/** The family a notice folds by, or null when it stands alone. */
export function foldFamily(n: SystemNotice, viewer: readonly string[]): NoticeFamily | null {
  if (neverFolds(n, viewer)) return null
  const fam = noticeFamily(n.code)
  // Nothing to name it by: it stands alone.
  if (!fam || !noticeSubject(n)) return null
  return fam
}

/** A group's row key in the render window: its first member's id, which
 *  stays while the group grows (a prefix keeps it apart from that
 *  member's own row inside it). */
export const NOTICE_GROUP_KEY_PREFIX = 'notice-group:'
export function noticeGroupKey(firstId: string): string {
  return `${NOTICE_GROUP_KEY_PREFIX}${firstId}`
}

/** One row of the drawn Thread: a message (or a notice that stands alone),
 *  or a folded run of notices. `start`/`end` index the input list. */
export type ThreadUnit =
  | { kind: 'row'; key: string; start: number; end: number; item: OverlayThreadItem }
  | {
      kind: 'group'
      key: string
      /** The first member's id (what its open state is kept by). */
      id: string
      start: number
      end: number
      family: NoticeFamily
      members: OverlayThreadItem[]
      notices: SystemNotice[]
    }

const parsed = new WeakMap<OverlayThreadItem['doc'], SystemNotice | null>()
function noticeOf(item: OverlayThreadItem): SystemNotice | null {
  if (item.pending) return null
  if (parsed.has(item.doc)) return parsed.get(item.doc) ?? null
  const n = parseSystemNotice(item)
  parsed.set(item.doc, n)
  return n
}

/** Fold the loaded Thread. `on`: the server posts notices (without the
 *  feature they draw as bubbles, so nothing folds). `viewer`: the names
 *  that are the viewer (`noticeViewerNames`). */
export function foldThreadNotices(items: readonly OverlayThreadItem[], o: { on: boolean; viewer: readonly string[] }): ThreadUnit[] {
  const out: ThreadUnit[] = []
  const notices = items.map((it) => (o.on ? noticeOf(it) : null))
  const fams = notices.map((n) => (n ? foldFamily(n, o.viewer) : null))
  let i = 0
  while (i < items.length) {
    const fam = fams[i]
    let j = i + 1
    if (fam) while (j < items.length && fams[j] === fam) j++
    if (fam && j - i >= MIN_GROUP) {
      const members = items.slice(i, j)
      out.push({
        kind: 'group',
        key: noticeGroupKey(members[0].id),
        id: members[0].id,
        start: i,
        end: j,
        family: fam,
        members,
        notices: notices.slice(i, j) as SystemNotice[],
      })
    } else {
      for (let k = i; k < j; k++) out.push({ kind: 'row', key: items[k].id, start: k, end: k + 1, item: items[k] })
    }
    i = j
  }
  return out
}

/** The input range [lo, hi) the units `lo`..`hi` cover. */
export function unitItemRange(units: readonly ThreadUnit[], lo: number, hi: number, len: number): { lo: number; hi: number } {
  return { lo: units[lo]?.start ?? len, hi: hi < units.length ? (units[hi]?.start ?? len) : len }
}

// ── Words ─────────────────────────────────────────────────────────────

function countPhrase(family: NoticeFamily, members: readonly SystemNotice[]): string {
  const row = NOTICE_FAMILIES[family]
  const n = members.length
  const verbs = new Set(members.map((m) => (has(row.codes, m.code) ? row.codes[m.code] : '')))
  const verb = verbs.size === 1 ? [...verbs][0] : ''
  return verb ? `${n} ${row.noun} ${verb}` : `${n} ${row.mixed}`
}

export interface GroupWords {
  /** "4 jobs added" (weight 500, the primary colour). */
  count: string
  /** "this workspace’s agent", or null: actors differ or aren't known. */
  by: string | null
  /** The names shown, oldest first (bold, never broken). */
  names: string[]
  /** How many more names there are ("and N more"); 0 for none. */
  more: number
  /** "4 jobs added by this workspace’s agent": the label and the head of
   *  the words. */
  label: string
  /** The whole line: "4 jobs added by this workspace’s agent: a, b, c and d". */
  text: string
}

/** "a", "a and b", "a, b and c". */
export function joinNames(parts: readonly string[]): string {
  if (parts.length <= 1) return parts[0] ?? ''
  return `${parts.slice(0, -1).join(', ')} and ${parts[parts.length - 1]}`
}

/** The group row's words. Names: each distinct subject once, oldest first;
 *  up to four are all named, five or more name three, then "and N more". */
export function groupWords(family: NoticeFamily, members: readonly SystemNotice[]): GroupWords {
  const count = countPhrase(family, members)
  const actors = members.map(noticeActor)
  const first = actors[0]
  const by = first && actors.every((a) => a && a.key === first.key) ? first.words : null
  const all: string[] = []
  const seen = new Set<string>()
  for (const m of members) {
    const s = noticeSubject(m)
    if (!s || seen.has(s)) continue
    seen.add(s)
    all.push(s)
  }
  const names = all.length <= 4 ? all : all.slice(0, 3)
  const more = all.length - names.length
  const label = by ? `${count} by ${by}` : count
  const list = more ? `${names.join(', ')} and ${more} more` : joinNames(names)
  return { count, by, names, more, label, text: list ? `${label}: ${list}` : label }
}

/** The group row's spoken label: "4 jobs added by this workspace’s agent,
 *  2:10 – 3:45 PM. Show them." (", new" before the time when it holds
 *  unread; no time when no member has one). */
export function groupAriaLabel(words: GroupWords, open: boolean, unread: boolean, span: string): string {
  return `${words.label}${unread ? ', new' : ''}${span ? `, ${span}` : ''}. ${open ? 'Hide' : 'Show'} them.`
}

/** Does the group hold unread notices? A member is unread when its seq is
 *  past the read cursor as this view opened (`floor`, null: nothing was
 *  unread), or it arrived while the reader was scrolled up (`arrivals`). */
export function groupUnread(members: readonly OverlayThreadItem[], floor: number | null, arrivals: ReadonlySet<string>): boolean {
  return members.some((m) => (floor != null && m.seq > floor) || arrivals.has(m.id))
}
