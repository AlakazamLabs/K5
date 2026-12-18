// Notice groups' rules (0.47.7; the phone's are the
// same): which notices fold, what breaks a run, and the group's words.
import { describe, expect, it } from 'vitest'
import type { OverlayThreadItem } from '@/components/SessionView/overlayThread'
import { PRODUCT_NAME } from '@/lib/brand'
import { OWNER_VIEWER } from '@/lib/thread-viewer'
import {
  actorFromWords,
  foldThreadNotices,
  groupAriaLabel,
  groupUnread,
  groupWords,
  mentionsViewer,
  NOTICE_FAMILIES,
  noticeFamily,
  noticeGroupKey,
  noticeViewerNames,
  subjectFromWords,
  unitItemRange,
  type ThreadUnit,
} from './noticeGroups'
import { parseNoticeActor, parseSystemNotice, type SystemNotice } from './systemNotice'
import {
  ADA_ACTOR,
  AGENT_ACTOR,
  BROKEN_THREAD,
  FAMILIES_THREAD,
  FOLDED_THREAD,
  MIXED_THREAD,
  OLD_SERVER_THREAD,
  OWNER_ACTOR,
  agentMessage,
  codeNotice,
  jobNotice,
  jobWords,
  personMessage,
  secretsPaused,
  type JobVerb,
} from './noticeGroups.fixtures'

const P = PRODUCT_NAME
const fold = (items: OverlayThreadItem[], viewer: string[] = []): ThreadUnit[] => foldThreadNotices(items, { on: true, viewer })
/** The fold as `g:<ids>` for a group and the id for a row. */
const shape = (units: ThreadUnit[]): string[] =>
  units.map((u) => (u.kind === 'group' ? `g:${u.members.map((m) => m.id).join(',')}` : u.key))

function notice(item: OverlayThreadItem): SystemNotice {
  const n = parseSystemNotice(item)
  if (!n) throw new Error(`${item.id} is not a notice`)
  return n
}

/** `n` notices with `code`, a minute apart. */
function run(n: number, verb: JobVerb = 'added', o: Parameters<typeof jobNotice>[4] = {}): OverlayThreadItem[] {
  return Array.from({ length: n }, (_, i) => jobNotice(`n${i + 1}`, i + 1, `job-${i + 1}`, verb, o))
}

function wordsOf(items: OverlayThreadItem[]) {
  const units = fold(items)
  const g = units.find((u) => u.kind === 'group')
  if (!g || g.kind !== 'group') throw new Error(`no group in ${shape(units).join(' ')}`)
  return groupWords(g.family, g.notices)
}

describe('what folds', () => {
  it.each(['job.added', 'job.changed', 'job.removed', 'job.changes_summary'])('%s is a job change', (code) => {
    expect(noticeFamily(code)).toBe('job')
    expect(shape(fold(run(3, 'added', { code })))).toEqual(['g:n1,n2,n3'])
  })

  it('folds the four job codes together as one family', () => {
    const items = [
      jobNotice('a', 1, 'a', 'added'),
      jobNotice('b', 2, 'b', 'changed'),
      jobNotice('c', 3, 'c', 'removed'),
      jobNotice('d', 4, 'd', 'changed', { code: 'job.changes_summary' }),
    ]
    expect(shape(fold(items))).toEqual(['g:a,b,c,d'])
  })

  it.each([
    ['job.ran', 'job-ran'],
    ['reminder.set', 'reminder'],
    ['reminder.fired', 'reminder'],
    ['heartbeat.changed.schedule', 'heartbeat'],
    ['heartbeat.changed.enabled', 'heartbeat'],
    ['sidecar.landed', 'sidecar'],
    ['sidecar.retired', 'sidecar'],
  ])('%s is in the %s family and folds at 3', (code, family) => {
    expect(noticeFamily(code)).toBe(family)
    const items = [1, 2, 3].map((i) => codeNotice(`n${i}`, i, code, `x${i}`))
    expect(shape(fold(items))).toEqual(['g:n1,n2,n3'])
    expect(shape(fold(items.slice(0, 2)))).toEqual(['n1', 'n2'])
  })

  it('the table has exactly the five families, and every listed code maps back to its family', () => {
    expect(Object.keys(NOTICE_FAMILIES).sort()).toEqual(['heartbeat', 'job', 'job-ran', 'reminder', 'sidecar'])
    for (const [fam, row] of Object.entries(NOTICE_FAMILIES)) {
      for (const code of Object.keys(row.codes)) expect(noticeFamily(code)).toBe(fam)
    }
    // The whole list of codes that may fold: adding one is a decision.
    expect(Object.values(NOTICE_FAMILIES).flatMap((row) => Object.keys(row.codes)).sort()).toEqual([
      'heartbeat.changed.enabled',
      'heartbeat.changed.schedule',
      'job.added',
      'job.changed',
      'job.changes_summary',
      'job.ran',
      'job.removed',
      'reminder.fired',
      'reminder.set',
      'sidecar.landed',
      'sidecar.retired',
    ])
  })

  it('folds 3 in a row, never 2', () => {
    expect(shape(fold(run(2)))).toEqual(['n1', 'n2'])
    expect(shape(fold(run(3)))).toEqual(['g:n1,n2,n3'])
  })

  it('keys a group by its first member, which stays as the group grows', () => {
    const three = fold(run(3))
    const five = fold(run(5))
    expect(three[0].key).toBe(noticeGroupKey('n1'))
    expect(five[0].key).toBe(noticeGroupKey('n1'))
    expect(five[0].kind === 'group' && five[0].members.length).toBe(5)
  })

  it('draws nothing folded on a server without notices (they are bubbles there)', () => {
    expect(shape(foldThreadNotices(run(4), { on: false, viewer: [] }))).toEqual(['n1', 'n2', 'n3', 'n4'])
  })

  it('folds the FOLDED_THREAD fixture into one group between the messages', () => {
    expect(shape(fold(FOLDED_THREAD))).toEqual(['m1', 'g:j1,j2,j3,j4', 'a1'])
  })
})

describe('never folds, and breaks a run', () => {
  const unknownCodes = [
    'job.secrets_paused',
    'job.grant_added',
    'job.grants_moved',
    'job.edited',
    'heartbeat.when.renamed',
    'heartbeat.wakeup_waiting',
    // Near a listed code is not listed.
    'heartbeat.changed',
    'heartbeat.changedx',
    'heartbeat.changed.save_failed',
    'heartbeat.changed.error',
    'heartbeat.changed.denied',
    'heartbeat.changed.secrets_paused',
    'heartbeat.changed.schedule.failed',
    'job.added.failed',
    'sidecar.landed_with_conflicts',
    '',
    'constructor',
    'reminder.missed',
    'reminder.undeliverable',
    'sidecar.land_conflict',
    'llm.out_of_usage.switched',
    'turn.changes',
  ]
  it.each(unknownCodes)('%s is not in the family table', (code) => {
    expect(noticeFamily(code)).toBeNull()
    expect(shape(fold(run(3, 'added', { code })))).toEqual(['n1', 'n2', 'n3'])
  })

  it.each([['error'], ['warning'], ['security'], ['INFO'], [''], [undefined], [null], [7]])('a kind the app does not know (%s) never folds, whatever its code', (kind) => {
    const items = run(3).map((it) => ({ ...it, doc: { ...it.doc, systemNotice: { ...(it.doc.systemNotice as object), kind } } })) as OverlayThreadItem[]
    expect(shape(fold(items))).toEqual(['n1', 'n2', 'n3'])
    // It still draws, in the neutral tone.
    expect(notice(items[0]).kind).toBe('info')
    expect(notice(items[0]).unknownKind).toBe(true)
  })

  it('a notice of another family breaks a run (job changes and job runs never mix)', () => {
    const items = [
      jobNotice('a', 1, 'a', 'added'),
      jobNotice('b', 2, 'b', 'added'),
      codeNotice('r', 3, 'job.ran', 'a', null),
      jobNotice('c', 4, 'c', 'added'),
      jobNotice('d', 5, 'd', 'added'),
    ]
    expect(shape(fold(items))).toEqual(['a', 'b', 'r', 'c', 'd'])
    // Each family folds on its own side of the change.
    const two = [...run(3), codeNotice('r1', 4, 'job.ran', 'x', null), codeNotice('r2', 5, 'job.ran', 'y', null), codeNotice('r3', 6, 'job.ran', 'z', null)]
    expect(shape(fold(two))).toEqual(['g:n1,n2,n3', 'g:r1,r2,r3'])
  })

  it('cuts FAMILIES_THREAD into one group per family; its last two pairs stay apart', () => {
    expect(shape(fold(FAMILIES_THREAD))).toEqual(['f0', 'g:r1,r2,r3', 'g:m1,m2,m3', 'g:h1,h2,h3', 'g:s1,s2,s3', 'c1', 'c2', 'c3', 'c4'])
  })

  it.each([
    ['a secrets pause', (i: number) => secretsPaused(`s${i}`, i, 'backup-db')],
    ['a new grant', (i: number) => jobNotice(`s${i}`, i, 'backup-db', 'changed', { code: 'job.grant_added' })],
    ['a delivery warning', (i: number) => jobNotice(`s${i}`, i, 'x', 'added', { code: 'delivery.not_taken.never_read_in', kind: 'delivery' })],
    ['a failure posted as info', (i: number) => jobNotice(`s${i}`, i, 'x', 'added', { code: 'reminder.missed' })],
    ['an undeliverable reminder posted as info', (i: number) => jobNotice(`s${i}`, i, 'x', 'added', { code: 'reminder.undeliverable' })],
    ['a *.failed code', (i: number) => jobNotice(`s${i}`, i, 'x', 'added', { code: 'job.run.failed' })],
    ['an access change posted as info', (i: number) => jobNotice(`s${i}`, i, 'x', 'added', { code: 'app.test_guest_added' })],
    ['a vault grant', (i: number) => jobNotice(`s${i}`, i, 'x', 'added', { code: 'vault.granted' })],
    ['an agent message', (i: number) => agentMessage(`s${i}`, i)],
    ['a person message', (i: number) => personMessage(`s${i}`, i)],
  ])('%s between job changes breaks the run', (_what, breaker) => {
    const items = [...run(2), breaker(3), jobNotice('n4', 4, 'job-4', 'added'), jobNotice('n5', 5, 'job-5', 'added')]
    expect(shape(fold(items))).toEqual(['n1', 'n2', 's3', 'n4', 'n5'])
  })

  it('a job change with actions never folds (a notice with buttons stands alone)', () => {
    const action = { id: 'resend', label: 'Send again', route: '/cli/thread/resend', body: {} }
    const items = [...run(2), jobNotice('x', 3, 'x', 'added', { actions: [action] }), jobNotice('n4', 4, 'job-4', 'added')]
    expect(shape(fold(items))).toEqual(['n1', 'n2', 'x', 'n4'])
  })

  it('a job change of another kind (action, delivery) never folds', () => {
    expect(shape(fold(run(3, 'added', { kind: 'action' })))).toEqual(['n1', 'n2', 'n3'])
    expect(shape(fold(run(3, 'added', { kind: 'delivery' })))).toEqual(['n1', 'n2', 'n3'])
  })

  it('a notice that mentions the viewer never folds', () => {
    const items = [...run(2), jobNotice('x', 3, 'x', 'added', { body: `${P}: job **x** added by Owner: notifies ada when it fails.` }), jobNotice('n4', 4, 'job-4', 'added')]
    expect(shape(fold(items, ['ada']))).toEqual(['n1', 'n2', 'x', 'n4'])
    // Someone else looking: it folds with the others.
    expect(shape(fold(items, ['grace']))).toEqual(['g:n1,n2,x,n4'])
  })

  it('a summary line of the viewer’s own changes folds for them (the actor field, not the words)', () => {
    const mine = { actor: ADA_ACTOR }
    const summary = `${P}: job **job-3** changed 4 more times by ada since 14:05; now every hour, runs \`scripts/job-3.sh\` (timeout 10m).`
    const items = [
      jobNotice('n1', 1, 'job-1', 'added', mine),
      jobNotice('n2', 2, 'job-2', 'changed', mine),
      jobNotice('n3', 3, 'job-3', 'changed', { ...mine, code: 'job.changes_summary', body: summary }),
    ]
    expect(shape(fold(items, ['ada']))).toEqual(['g:n1,n2,n3'])
    expect(groupWords('job', items.map(notice)).text).toBe('3 job changes by ada: job-1, job-2 and job-3')
  })

  it('a job with nothing to name it by stands alone', () => {
    const items = [...run(2, 'added', { old: true }), jobNotice('x', 3, 'x', 'added', { old: true, body: 'a job was added' })]
    expect(shape(fold(items))).toEqual(['n1', 'n2', 'x'])
  })

  it('cuts BROKEN_THREAD into runs of two: nothing folds', () => {
    expect(shape(fold(BROKEN_THREAD))).toEqual(BROKEN_THREAD.map((it) => it.id))
  })
})

describe('mentions the viewer', () => {
  const n = (body: string): SystemNotice => notice(jobNotice('x', 1, 'x', 'added', { body }))
  it('matches the login as a whole word, any case, with or without @', () => {
    expect(mentionsViewer(n(`${P}: job **x** added: tell Ada.`), ['ada'])).toBe(true)
    expect(mentionsViewer(n(`${P}: job **x** added: tell ADA`), ['ada'])).toBe(true)
    expect(mentionsViewer(n(`${P}: job **x** added: tell @ada.`), ['ada'])).toBe(true)
    expect(mentionsViewer(n(`${P}: job **x** added: tell @Ada, then retry`), ['ada'])).toBe(true)
  })
  it('the display name does not count (only logins are names)', () => {
    expect(mentionsViewer(n(`${P}: job **x** added: tell Ada Lovelace.`), noticeViewerNames({ principal: 'alovelace', aliases: [] }))).toBe(false)
  })
  it('is not the actor: the actor field’s login, in any family’s wording', () => {
    const ada = (code: string, body: string): SystemNotice => notice(jobNotice('x', 1, 'x', 'changed', { code, actor: ADA_ACTOR, body }))
    expect(mentionsViewer(ada('job.added', jobWords('x', 'added', 'ada')), ['ada'])).toBe(false)
    // The daemon's summary isn't a "… by <actor>" tail.
    const summary = `${P}: job **x** changed 3 more times by ada since 14:05; now every hour, runs \`scripts/x.sh\`.`
    expect(mentionsViewer(ada('job.changes_summary', summary), ['ada'])).toBe(false)
    expect(mentionsViewer(ada('reminder.set', `${P}: reminder **standup** set by ada.`), ['Ada'])).toBe(false)
    // Another viewer isn't named; and ada named while the field says someone
    // else made the change is a mention of ada.
    expect(mentionsViewer(ada('job.changes_summary', summary), ['grace'])).toBe(false)
    expect(mentionsViewer(notice(jobNotice('x', 1, 'x', 'changed', { code: 'job.changes_summary', body: summary })), ['ada'])).toBe(true)
  })
  it('a notice the viewer caused still mentions them when its words name them beside "by …"', () => {
    const ada = (body: string): SystemNotice => notice(jobNotice('x', 1, 'x', 'changed', { actor: ADA_ACTOR, body }))
    expect(mentionsViewer(ada(`${P}: job **x** changed by ada: tells @ada when it fails.`), ['ada'])).toBe(true)
    expect(mentionsViewer(ada(`${P}: job **x** changed by ada: ada reviews it on Friday.`), ['ada'])).toBe(true)
    // Their login or their name after "by" is who did it, nothing more.
    expect(mentionsViewer(ada(`${P}: job **x** changed by Ada.`), ['ada'])).toBe(false)
    const items = [...run(2, 'added', { actor: ADA_ACTOR }), jobNotice('x', 3, 'x', 'changed', { actor: ADA_ACTOR, body: `${P}: job **x** changed by ada: tells @ada when it fails.` })]
    expect(shape(fold(items, ['ada']))).toEqual(['n1', 'n2', 'x'])
  })
  it('without the field (an older server), the "by …" phrase is cut', () => {
    expect(mentionsViewer(notice(jobNotice('x', 1, 'x', 'added', { old: true, actor: ADA_ACTOR })), ['ada'])).toBe(false)
  })
  it('is not a longer name or a path', () => {
    expect(mentionsViewer(n(`${P}: job **ada-backup** added by Owner.`), ['ada'])).toBe(false)
    expect(mentionsViewer(n(`${P}: job **x** added by Owner: secrets granted to job:ada.`), ['ada'])).toBe(false)
  })
  it('names the viewer by their logins, never the word owner', () => {
    expect(noticeViewerNames(OWNER_VIEWER)).toEqual([])
    expect(noticeViewerNames({ principal: 'owner', aliases: ['ada'] })).toEqual(['ada'])
    expect(noticeViewerNames({ principal: 'ada', aliases: [] })).toEqual(['ada'])
    expect(noticeViewerNames(null)).toEqual([])
  })
})

describe('each family’s words: all one verb, else the mixed noun', () => {
  const words = (codes: string[], actor: Parameters<typeof codeNotice>[4] = AGENT_ACTOR): string =>
    wordsOf(codes.map((code, i) => codeNotice(`n${i + 1}`, i + 1, code, `x${i + 1}`, actor))).text

  it.each([
    [['job.ran', 'job.ran', 'job.ran'], '3 jobs ran'],
    [['reminder.set', 'reminder.set', 'reminder.set'], '3 reminders set'],
    [['reminder.fired', 'reminder.fired', 'reminder.fired'], '3 reminders fired'],
    [['reminder.set', 'reminder.fired', 'reminder.set'], '3 reminder updates'],
    [['heartbeat.changed.schedule', 'heartbeat.changed.schedule', 'heartbeat.changed.enabled'], '3 heartbeat changes'],
    [['heartbeat.changed.schedule', 'heartbeat.changed.schedule', 'heartbeat.changed.schedule'], '3 heartbeat changes'],
    [['sidecar.landed', 'sidecar.landed', 'sidecar.landed'], '3 sidecars landed'],
    [['sidecar.retired', 'sidecar.retired', 'sidecar.retired'], '3 sidecars retired'],
    [['sidecar.landed', 'sidecar.retired', 'sidecar.landed'], '3 sidecar changes'],
  ])('%j reads "%s"', (codes, count) => {
    expect(words(codes)).toBe(`${count} by this workspace’s agent: x1, x2 and x3`)
  })

  it('job runs have no actor: no "by …"', () => {
    expect(words(['job.ran', 'job.ran', 'job.ran', 'job.ran', 'job.ran'], null)).toBe('5 jobs ran: x1, x2, x3 and 2 more')
  })

  it('FAMILIES_THREAD’s groups read as the table says', () => {
    const texts = fold(FAMILIES_THREAD).flatMap((u) => (u.kind === 'group' ? [groupWords(u.family, u.notices).text] : []))
    expect(texts).toEqual([
      '3 jobs ran: collect-stats, backup-db and sync-prices',
      '3 reminder updates by this workspace’s agent: standup, invoices and renewals',
      '3 heartbeat changes by this workspace’s agent: triage, digest and inbox',
      '3 sidecars landed by this workspace’s agent: fix-login, docs-pass and perf-tune',
    ])
  })
})

describe('the group words', () => {
  it('names one verb: "4 jobs added by this workspace’s agent: a, b, c and d" (curly apostrophe)', () => {
    const w = wordsOf(FOLDED_THREAD)
    expect(w.text).toBe('4 jobs added by this workspace’s agent: collect-stats, backup-db, sync-prices and rotate-logs')
    expect(w.count).toBe('4 jobs added')
    expect(w.by).toBe('this workspace’s agent')
    expect(w.label).toBe('4 jobs added by this workspace’s agent')
    expect(w.text).not.toContain("'")
  })

  it.each([
    ['changed', '3 jobs changed'],
    ['removed', '3 jobs removed'],
  ] as const)('only job.%s reads "%s"', (verb, count) => {
    expect(wordsOf(run(3, verb)).count).toBe(count)
  })

  it('mixed verbs, or a summary among them, read "N job changes"', () => {
    expect(wordsOf([jobNotice('a', 1, 'a', 'added'), jobNotice('b', 2, 'b', 'removed'), jobNotice('c', 3, 'c', 'added')]).count).toBe('3 job changes')
    expect(wordsOf(run(3, 'changed', { code: 'job.changes_summary' })).count).toBe('3 job changes')
    expect(wordsOf([...run(2), jobNotice('s', 3, 's', 'changed', { code: 'job.changes_summary' })]).count).toBe('3 job changes')
  })

  it('names exactly four in full; five or more name three, then "and N more"', () => {
    expect(wordsOf(run(4)).text).toBe('4 jobs added by this workspace’s agent: job-1, job-2, job-3 and job-4')
    const five = wordsOf(run(5))
    expect(five.names).toEqual(['job-1', 'job-2', 'job-3'])
    expect(five.more).toBe(2)
    expect(five.text).toBe('5 jobs added by this workspace’s agent: job-1, job-2, job-3 and 2 more')
    expect(wordsOf(run(3)).text).toBe('3 jobs added by this workspace’s agent: job-1, job-2 and job-3')
  })

  it('names each job once, oldest first (the daemon summary of a job named before)', () => {
    const items = [jobNotice('a', 1, 'a', 'added'), jobNotice('b', 2, 'b', 'added'), jobNotice('a2', 3, 'a', 'changed', { code: 'job.changes_summary' })]
    const w = wordsOf(items)
    expect(w.count).toBe('3 job changes')
    expect(w.names).toEqual(['a', 'b'])
    expect(w.text).toBe('3 job changes by this workspace’s agent: a and b')
  })

  it('shows a subject as written (a wake-when notice is <name>.when)', () => {
    const items = run(3).map((it, i) => (i === 1 ? jobNotice('w', 2, 'nightly.when', 'changed') : it))
    expect(wordsOf(items).names).toEqual(['job-1', 'nightly.when', 'job-3'])
  })

  it('drops "by …" when the actors differ (they never split a run)', () => {
    expect(shape(fold(MIXED_THREAD))).toEqual(['m1', 'g:x1,x2,x3,x4,x5,x6'])
    const w = wordsOf(MIXED_THREAD)
    expect(w.by).toBeNull()
    expect(w.text).toBe('6 job changes: collect-stats, backup-db, sync-prices and 3 more')
  })

  it.each([
    ['the owner token', OWNER_ACTOR, 'Owner'],
    ['a login', ADA_ACTOR, 'ada'],
    ['the workspace’s own agent', AGENT_ACTOR, 'this workspace’s agent'],
    ['another agent', { field: { kind: 'agent', login: 'ops-bot' }, words: 'ops-bot' }, 'ops-bot'],
  ])('words the actor field for %s', (_who, actor, by) => {
    expect(wordsOf(run(3, 'added', { actor })).by).toBe(by)
  })

  it('reads the actor field in its string form (agent:, login:, owner)', () => {
    expect(parseNoticeActor('owner')).toEqual({ kind: 'owner', login: 'owner' })
    expect(parseNoticeActor('login:ada')).toEqual({ kind: 'user', login: 'ada' })
    expect(parseNoticeActor('agent:ops-bot')).toEqual({ kind: 'agent', login: 'ops-bot' })
    expect(parseNoticeActor({ kind: 'user', login: 'ada', name: 'Ada' })).toEqual({ kind: 'user', login: 'ada', name: 'Ada' })
    expect(parseNoticeActor('nonsense')).toBeNull()
    expect(parseNoticeActor('')).toBeNull()
    expect(wordsOf(run(3, 'added', { actor: { field: 'login:ada', words: 'ada' } })).by).toBe('ada')
  })

  it('the fields win over the words when both are there', () => {
    const items = run(3).map((it) => ({
      ...it,
      doc: { ...it.doc, body: jobWords('wrong-name', 'added', 'someone-else'), systemNotice: { ...(it.doc.systemNotice as object), subject: `field-${it.id}`, actor: { kind: 'user', login: 'ada' } } },
    }))
    const w = wordsOf(items)
    expect(w.names).toEqual(['field-n1', 'field-n2', 'field-n3'])
    expect(w.by).toBe('ada')
  })

  it('an older server (no fields): the name and the actor come from the words', () => {
    expect(notice(OLD_SERVER_THREAD[1]).subject).toBeUndefined()
    expect(notice(OLD_SERVER_THREAD[1]).actor).toBeUndefined()
    expect(shape(fold(OLD_SERVER_THREAD))).toEqual(['m1', 'g:j1,j2,j3,j4', 'a1'])
    expect(wordsOf(OLD_SERVER_THREAD).text).toBe(wordsOf(FOLDED_THREAD).text)
    expect(subjectFromWords(jobWords('collect-stats', 'removed', 'Owner'))).toBe('collect-stats')
    expect(actorFromWords(jobWords('collect-stats', 'removed', 'Owner'))).toBe('Owner')
    expect(actorFromWords(jobWords('collect-stats', 'added', "this workspace's agent"))).toBe('this workspace’s agent')
    // Mixed actors in the words drop "by …" too.
    const mixed = [jobNotice('a', 1, 'a', 'added', { old: true }), jobNotice('b', 2, 'b', 'added', { old: true, actor: OWNER_ACTOR }), jobNotice('c', 3, 'c', 'added', { old: true })]
    expect(wordsOf(mixed).text).toBe('3 jobs added: a, b and c')
  })

  it('speaks Show / Hide, and ", new" when it holds unread', () => {
    const w = wordsOf(FOLDED_THREAD)
    expect(groupAriaLabel(w, false, false, '2:10 PM')).toBe('4 jobs added by this workspace’s agent, 2:10 PM. Show them.')
    expect(groupAriaLabel(w, true, false, '2:10 PM')).toBe('4 jobs added by this workspace’s agent, 2:10 PM. Hide them.')
    expect(groupAriaLabel(w, false, true, '2:10 PM')).toBe('4 jobs added by this workspace’s agent, new, 2:10 PM. Show them.')
  })

  it('leaves the time out when no member has one', () => {
    const w = wordsOf(FOLDED_THREAD)
    expect(groupAriaLabel(w, false, false, '')).toBe('4 jobs added by this workspace’s agent. Show them.')
    expect(groupAriaLabel(w, false, true, '')).toBe('4 jobs added by this workspace’s agent, new. Show them.')
  })
})

describe('live and unread', () => {
  it('a new same-family notice joins the group: same key, the first names stay, count and more move', () => {
    const before = fold(run(5))
    const after = fold([...run(5), jobNotice('n6', 6, 'job-6', 'added')])
    expect(before.map((u) => u.key)).toEqual(after.map((u) => u.key))
    const [b, a] = [before[0], after[0]]
    if (b.kind !== 'group' || a.kind !== 'group') throw new Error('not groups')
    expect(groupWords(a.family, a.notices).names).toEqual(groupWords(b.family, b.notices).names)
    expect(groupWords(a.family, a.notices).text).toBe('6 jobs added by this workspace’s agent: job-1, job-2, job-3 and 3 more')
  })

  it('two singles and a third arriving make a new group (it takes the first single’s place)', () => {
    expect(shape(fold(run(2)))).toEqual(['n1', 'n2'])
    expect(shape(fold(run(3)))).toEqual(['g:n1,n2,n3'])
  })

  it('a group is unread when a member is past the read cursor or arrived while scrolled up', () => {
    const members = run(3)
    expect(groupUnread(members, null, new Set())).toBe(false)
    expect(groupUnread(members, 3, new Set())).toBe(false)
    expect(groupUnread(members, 2, new Set())).toBe(true)
    expect(groupUnread(members, null, new Set(['n2']))).toBe(true)
  })

  it('maps the window’s rows back to messages (a group is one row)', () => {
    const units = fold(FOLDED_THREAD)
    expect(unitItemRange(units, 0, 3, FOLDED_THREAD.length)).toEqual({ lo: 0, hi: 6 })
    expect(unitItemRange(units, 1, 2, FOLDED_THREAD.length)).toEqual({ lo: 1, hi: 5 })
    expect(unitItemRange(units, 2, 3, FOLDED_THREAD.length)).toEqual({ lo: 5, hi: 6 })
    expect(unitItemRange(units, 3, 3, FOLDED_THREAD.length)).toEqual({ lo: 6, hi: 6 })
  })

  it('never folds a pending send', () => {
    const items = run(3)
    items[2] = { ...items[2], pending: { state: 'sending', clientMsgId: 'c' } } as OverlayThreadItem
    expect(shape(fold(items))).toEqual(['n1', 'n2', 'n3'])
  })
})
