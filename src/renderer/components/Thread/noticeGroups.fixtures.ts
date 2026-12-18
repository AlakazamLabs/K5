// Thread fixtures for notice groups (0.47.7): K2's
// job notices as the daemon posts them (its words, "K2: " and the straight
// apostrophe and all; `subject` and `actor` from 0.46.19 servers, absent on
// older ones), and the Threads the look shots draws:
//
//   - FOLDED_THREAD: four jobs added by the agent between two messages:
//     one closed group ("4 jobs added by this workspace’s agent: …").
//   - MIXED_THREAD: six job changes by two actors: "6 job changes: a, b, c
//     and 3 more" (no "by …").
//   - BROKEN_THREAD: a run cut by a secrets pause and by an agent message:
//     no group of 3 is left, every notice stands alone (with its time).
//   - OLD_SERVER_THREAD: FOLDED_THREAD without the fields (the words only).
//   - FAMILIES_THREAD: a group of each other family (3 jobs ran, 3 reminder
//     updates, 3 heartbeat changes, 3 sidecars landed), then two job changes
//     and two job runs that stay apart (two families never fold together).
//
// The open state is a click on FOLDED_THREAD's group; unread is the read
// cursor at or before its first notice.

import type { OverlayThreadItem } from '@/components/SessionView/overlayThread'
import { CLI_NAME, PRODUCT_NAME } from '@/lib/brand'
import { SYSTEM_AUTHOR } from './systemNotice.fixtures'

const P = PRODUCT_NAME
export const AGENT = 'website-agent'
export const T0 = 1_793_000_000

/** Who made the change, as the words say it (the daemon's straight ’). */
const OWN_AGENT = "this workspace's agent"

export type JobVerb = 'added' | 'changed' | 'removed'

export interface JobNoticeOpts {
  /** Who: the `actor` field (0.46.19) and the words' "by …". */
  actor?: { field: unknown; words: string }
  /** Leave `subject` and `actor` out (a server before 0.46.19). */
  old?: boolean
  code?: string
  kind?: string
  actions?: unknown[]
  /** The words, in place of the job line. */
  body?: string
}

/** The agent's own actor (`{agent, <handle>}`, worded "this workspace's agent"). */
export const AGENT_ACTOR = { field: { kind: 'agent', login: AGENT }, words: OWN_AGENT }
/** The owner token (`{owner, owner}`, worded "Owner"). */
export const OWNER_ACTOR = { field: { kind: 'owner', login: 'owner' }, words: 'Owner' }
/** A login (`{user, <username>}`, worded the username). */
export const ADA_ACTOR = { field: { kind: 'user', login: 'ada' }, words: 'ada' }

/** The words the daemon posts for a job change. */
export function jobWords(name: string, verb: JobVerb, by: string): string {
  if (verb === 'removed') return `${P}: job **${name}** removed by ${by}.`
  return `${P}: job **${name}** ${verb} by ${by}: every hour, runs \`scripts/${name}.sh\` (timeout 10m). It runs unattended with only the secrets granted to job:${name}. \`${CLI_NAME} job disable ${name}\` stops it.`
}

/** One job notice at `seq` (a minute apart). */
export function jobNotice(id: string, seq: number, name: string, verb: JobVerb, o: JobNoticeOpts = {}): OverlayThreadItem {
  const actor = o.actor ?? AGENT_ACTOR
  const systemNotice: Record<string, unknown> = { kind: o.kind ?? 'info', code: o.code ?? `job.${verb}` }
  if (o.actions) systemNotice.actions = o.actions
  if (!o.old) {
    systemNotice.subject = name
    systemNotice.actor = actor.field
  }
  return {
    collection: 'thread',
    seq,
    id,
    doc: {
      id,
      kind: 'text',
      from: SYSTEM_AUTHOR.login,
      to: AGENT,
      via: 'k2-job',
      body: o.body ?? jobWords(name, verb, actor.words),
      created_at: T0 + seq * 60,
      author: { ...SYSTEM_AUTHOR },
      systemNotice,
    },
  }
}

/** A job's secrets paused (`job.secrets_paused`, by K2 itself): never folds. */
export function secretsPaused(id: string, seq: number, name: string): OverlayThreadItem {
  return jobNotice(id, seq, name, 'changed', {
    code: 'job.secrets_paused',
    actor: { field: { ...SYSTEM_AUTHOR }, words: P },
    body: `${P}: job **${name}**'s secrets are paused until a person looks at its new command.`,
  })
}

export function agentMessage(id: string, seq: number, body = 'Done: the collectors are scheduled.'): OverlayThreadItem {
  return {
    collection: 'thread',
    seq,
    id,
    doc: { id, kind: 'text', from: AGENT, author: { kind: 'agent', login: AGENT }, body, created_at: T0 + seq * 60 },
  }
}

export function personMessage(id: string, seq: number, body = 'Schedule the four collectors.'): OverlayThreadItem {
  return {
    collection: 'thread',
    seq,
    id,
    doc: { id, kind: 'text', from: 'owner', via: 'compose', author: { kind: 'owner', login: 'owner' }, body, created_at: T0 + seq * 60 },
  }
}

export const FOLDED_NAMES = ['collect-stats', 'backup-db', 'sync-prices', 'rotate-logs'] as const

/** A message, four jobs added by the agent, its reply. */
export function foldedThread(o: { old?: boolean } = {}): OverlayThreadItem[] {
  return [
    personMessage('m1', 1),
    ...FOLDED_NAMES.map((name, i) => jobNotice(`j${i + 1}`, 2 + i, name, 'added', { old: o.old })),
    agentMessage('a1', 6),
  ]
}

export const FOLDED_THREAD = foldedThread()
export const OLD_SERVER_THREAD = foldedThread({ old: true })

/** Six changes by the agent and the owner: "6 job changes: …and 3 more". */
export const MIXED_THREAD: OverlayThreadItem[] = [
  personMessage('m1', 1),
  jobNotice('x1', 2, 'collect-stats', 'added'),
  jobNotice('x2', 3, 'backup-db', 'changed', { actor: OWNER_ACTOR }),
  jobNotice('x3', 4, 'sync-prices', 'removed'),
  jobNotice('x4', 5, 'rotate-logs', 'added', { actor: ADA_ACTOR }),
  jobNotice('x5', 6, 'warm-cache', 'changed'),
  jobNotice('x6', 7, 'prune-tmp', 'added'),
]

/** Two, a secrets pause, two, an agent message, two: nothing folds. */
export const BROKEN_THREAD: OverlayThreadItem[] = [
  jobNotice('b1', 1, 'collect-stats', 'added'),
  jobNotice('b2', 2, 'backup-db', 'added'),
  secretsPaused('b3', 3, 'backup-db'),
  jobNotice('b4', 4, 'sync-prices', 'added'),
  jobNotice('b5', 5, 'rotate-logs', 'added'),
  agentMessage('b6', 6),
  jobNotice('b7', 7, 'warm-cache', 'added'),
  jobNotice('b8', 8, 'prune-tmp', 'added'),
]

/** A notice of any family by `code`, about `name` (by the agent, unless
 *  `actor` is null: a job run has no actor). */
export function codeNotice(id: string, seq: number, code: string, name: string, actor: JobNoticeOpts['actor'] | null = AGENT_ACTOR): OverlayThreadItem {
  const by = actor ? ` by ${actor.words}` : ''
  const [what, ...rest] = code.split('.')
  const body = `${P}: ${what} **${name}** ${rest.join(' ')}${by}.`
  const item = jobNotice(id, seq, name, 'added', { code, ...(actor ? { actor } : {}), body })
  if (!actor) delete (item.doc.systemNotice as Record<string, unknown>).actor
  return item
}

/** One run of each other family in the table, back to back, then two job
 *  changes and two job runs (two families never fold together). */
export const FAMILIES_THREAD: OverlayThreadItem[] = [
  personMessage('f0', 1),
  codeNotice('r1', 2, 'job.ran', 'collect-stats', null),
  codeNotice('r2', 3, 'job.ran', 'backup-db', null),
  codeNotice('r3', 4, 'job.ran', 'sync-prices', null),
  codeNotice('m1', 5, 'reminder.set', 'standup'),
  codeNotice('m2', 6, 'reminder.fired', 'invoices'),
  codeNotice('m3', 7, 'reminder.set', 'renewals'),
  codeNotice('h1', 8, 'heartbeat.changed.schedule', 'triage'),
  codeNotice('h2', 9, 'heartbeat.changed.enabled', 'digest'),
  codeNotice('h3', 10, 'heartbeat.changed.schedule', 'inbox'),
  codeNotice('s1', 11, 'sidecar.landed', 'fix-login'),
  codeNotice('s2', 12, 'sidecar.landed', 'docs-pass'),
  codeNotice('s3', 13, 'sidecar.landed', 'perf-tune'),
  jobNotice('c1', 14, 'warm-cache', 'added'),
  jobNotice('c2', 15, 'prune-tmp', 'added'),
  codeNotice('c3', 16, 'job.ran', 'warm-cache', null),
  codeNotice('c4', 17, 'job.ran', 'prune-tmp', null),
]
