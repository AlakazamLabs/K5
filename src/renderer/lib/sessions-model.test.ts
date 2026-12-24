// The Sessions pane's rows: the roster's list, live state from the activity
// view, unread from the unread store.

import { describe, expect, it } from 'vitest'
import { buildSessionsModel, shortAge, type SessionsModelInput } from './sessions-model'
import type { RosterRow } from '@/stores/session-roster'
import type { ActivityRow } from '@/stores/session-events'
import type { UnseenDone } from '@/stores/activity'
import type { UnreadEntry } from '@/stores/unread'

const NOW = 1_800_000_000_000

function row(over: Partial<RosterRow>): RosterRow {
  return {
    address: null,
    handle: null,
    role: 'sidecar',
    cli: 'claude',
    preset: 'claude',
    state: 'idle',
    lastActiveAt: null,
    title: null,
    brief: null,
    conversationId: null,
    sessionId: null,
    agentName: 'tab-x',
    paneGroupId: null,
    worktree: null,
    branch: null,
    openedBy: null,
    attached: false,
    you: false,
    ...over,
  }
}

function act(agentName: string, display: ActivityRow['display'], since = NOW - 3 * 60_000): ActivityRow {
  return {
    sessionId: `s-${agentName}`,
    agentName,
    projectId: 'p-website',
    workspacePath: '/work/website',
    harness: 'claude',
    display,
    lead: { state: display === 'waiting' ? 'waiting' : display === 'working' ? 'working' : 'idle', outcome: 'none', since, promptId: null },
    children: { subagents: 0, shells: 0, monitors: 0, crons: 0, unknown: 0, owed: 0, waiting: 0 },
    turnStartedAt: since,
    evidenceAt: since,
    evidenceSource: 'hook',
    reason: '',
    staleSince: null,
    confirmed: true,
    rev: 1,
  }
}

function unread(id: string, over: Partial<UnreadEntry>): UnreadEntry {
  return { kind: 'thread', id, projectId: 'p-website', lastReadSeq: 0, lastSeq: 1, unread: 0, waiting: 0, muted: false, mutedUntil: null, ...over }
}

const PRIMARY = row({ role: 'main', agentName: 'p-website', address: 'website', conversationId: 'c-main', lastActiveAt: (NOW - 60_000) / 1000, title: 'Building the new pricing page' })
const REVIEWER = row({ agentName: 'tab-pg1', handle: 'reviewer', address: 'website/reviewer', paneGroupId: 'pg1', conversationId: 'c-rev', state: 'working' })
const RUNNER = row({ agentName: 'tab-pg2', handle: 'test-runner', address: 'website/test-runner', paneGroupId: 'pg2', cli: 'codex', conversationId: 'c-run' })
const DOCS = row({ agentName: 'tab-pg3', handle: 'docs', role: 'chat', paneGroupId: 'pg3', lastActiveAt: (NOW - 12 * 60_000) / 1000, title: 'brief: Changelog draft is ready' })
const TREE = row({ agentName: 'tab-pg4', handle: 'fix-nav', role: 'worktree', paneGroupId: 'pg4', branch: 'fix/nav' })
const BEAT = row({ agentName: 'p-website:hb:nightly', handle: 'hb:nightly', role: 'heartbeat' })
// An older or odd server's api row: never listed.
const API = row({ agentName: 'api-1', role: 'api' as RosterRow['role'] })

function input(over: Partial<SessionsModelInput> = {}): SessionsModelInput {
  return {
    rows: [PRIMARY, REVIEWER, RUNNER, DOCS, TREE, BEAT, API],
    ended: [],
    sidecars: { live: 3, cap: 8 },
    activity: { rows: new Map(), unseenDone: new Map() },
    unread: () => null,
    nowMs: NOW,
    ...over,
  }
}

function seed(rows: ActivityRow[]): SessionsModelInput['activity'] {
  return { rows: new Map(rows.map((r) => [r.sessionId, r])), unseenDone: new Map() }
}

describe('sessions model', () => {
  it('guard: the Primary row is named for the workspace agent (the Thread header\'s name), else Primary', () => {
    expect(buildSessionsModel(input({ primaryName: 'website' })).primary?.name).toBe('website')
    expect(buildSessionsModel(input({ primaryName: '  Nova  ' })).primary?.name).toBe('Nova')
    // Not known yet: Primary.
    expect(buildSessionsModel(input({ primaryName: null })).primary?.name).toBe('Primary')
    expect(buildSessionsModel(input({ primaryName: '  ' })).primary?.name).toBe('Primary')
    // Only the primary row: sidecars keep their handles.
    expect(buildSessionsModel(input({ primaryName: 'website' })).sidecars.map((s) => s.name)).toEqual(['reviewer', 'test-runner', 'docs'])
  })

  it('guard: chat role groups with Sidecars, worktree and heartbeat under Other, api never', () => {
    const m = buildSessionsModel(input())
    expect(m.primary?.agentName).toBe('p-website')
    expect(m.primary?.name).toBe('Primary')
    expect(m.sidecars.map((s) => s.name)).toEqual(['reviewer', 'test-runner', 'docs'])
    expect(m.other.map((s) => s.name)).toEqual(['fix-nav', 'hb:nightly'])
    expect(m.all.some((s) => (s.role as string) === 'api')).toBe(false)
    expect(m.all.map((s) => s.agentName)).toEqual(['p-website', 'tab-pg1', 'tab-pg2', 'tab-pg3', 'tab-pg4', 'p-website:hb:nightly'])
  })

  it('guard: state comes from activity rows, not the roster word', () => {
    // The roster said "working" for the reviewer; the activity view says idle.
    const m = buildSessionsModel(input({ activity: seed([act('tab-pg1', 'idle'), act('tab-pg2', 'working')]) }))
    const by = (n: string) => m.all.find((s) => s.agentName === n)
    expect(by('tab-pg1')?.state).toBe('idle')
    expect(by('tab-pg2')?.state).toBe('working')
    expect(by('tab-pg2')?.stateText).toBe('Working')
    expect(by('tab-pg2')?.age).toBe('3m')
    // Monitoring (only background work left) is its own state, the nav's.
    const mon = buildSessionsModel(input({ activity: seed([act('tab-pg2', 'monitoring')]) }))
    expect(mon.all.find((s) => s.agentName === 'tab-pg2')).toMatchObject({ state: 'monitoring', stateText: 'Monitoring', age: null })
  })

  it('guard: a stuck agent never looks idle or working: No update and Failed are their own states', () => {
    // Nothing heard from it for a while (the daemon's unverifiable).
    const stale = buildSessionsModel(input({ activity: seed([act('tab-pg1', 'unverifiable', NOW - 45 * 60_000)]) }))
    expect(stale.all.find((s) => s.agentName === 'tab-pg1')).toMatchObject({ state: 'no-update', stateText: 'No update', age: null })
    // Its last turn failed and nobody has looked yet: Failed, over Idle.
    const unseen = new Map<string, UnseenDone>([
      ['s-tab-pg2', { at: NOW, agentName: 'tab-pg2', projectId: 'p-website', workspacePath: '/work/website', outcome: 'failure' }],
    ])
    const failed = buildSessionsModel(input({ activity: { rows: seed([act('tab-pg2', 'idle')]).rows, unseenDone: unseen } }))
    expect(failed.all.find((s) => s.agentName === 'tab-pg2')).toMatchObject({ state: 'failed', stateText: 'Failed' })
    // Needs you and Working still win over a failed turn.
    const busy = buildSessionsModel(input({ activity: { rows: seed([act('tab-pg2', 'working')]).rows, unseenDone: unseen } }))
    expect(busy.all.find((s) => s.agentName === 'tab-pg2')?.state).toBe('working')
  })

  it('guard: a failed turn nobody has looked at wins over Monitoring, No update and Idle, in the nav\'s order', () => {
    // needs you > failed > monitoring > no update > idle (lib/agent-status.ts).
    const unseen = new Map<string, UnseenDone>([
      ['s-tab-pg2', { at: NOW, agentName: 'tab-pg2', projectId: 'p-website', workspacePath: '/work/website', outcome: 'failure' }],
    ])
    const with_ = (display: ActivityRow['display']) =>
      buildSessionsModel(input({ activity: { rows: seed([act('tab-pg2', display)]).rows, unseenDone: unseen } })).all.find((s) => s.agentName === 'tab-pg2')
    // A background shell or monitor left running: still Failed.
    expect(with_('monitoring')).toMatchObject({ state: 'failed', stateText: 'Failed' })
    expect(with_('unverifiable')).toMatchObject({ state: 'failed', stateText: 'Failed' })
    expect(with_('idle')).toMatchObject({ state: 'failed', stateText: 'Failed' })
    // Needs you still outranks it; a new turn is Working.
    expect(with_('waiting')?.state).toBe('needs-you')
    expect(with_('working')?.state).toBe('working')
  })

  it('guard: a failed turn nobody has looked at wins over Asleep too, as the nav lets it win over a session that is gone', () => {
    const sleeper = row({ agentName: 'tab-sleep', sessionId: 's-sleep', state: 'asleep' })
    const unseen = new Map<string, UnseenDone>([
      ['s-sleep', { at: NOW, agentName: 'tab-sleep', projectId: 'p-website', workspacePath: '/work/website', outcome: 'failure' }],
    ])
    const asleep = buildSessionsModel(input({ rows: [PRIMARY, sleeper] })).all.find((s) => s.agentName === 'tab-sleep')
    expect(asleep?.state).toBe('asleep')
    const failed = buildSessionsModel(input({ rows: [PRIMARY, sleeper], activity: { rows: new Map(), unseenDone: unseen } })).all.find((s) => s.agentName === 'tab-sleep')
    expect(failed).toMatchObject({ state: 'failed', stateText: 'Failed' })
  })

  it('guard: a row reads its own session\'s activity first, then its agent name\'s', () => {
    // A respawn left an older row under the agent name; the roster row's own
    // session is filed under another name.
    const old = { ...act('tab-pg1', 'working'), sessionId: 's-old' }
    const mine = { ...act('tab-pg1-respawn', 'idle'), sessionId: 's-new' }
    const rows = new Map([['s-old', old], ['s-new', mine]])
    const withSession = buildSessionsModel(input({ rows: [row({ ...REVIEWER, sessionId: 's-new' })], activity: { rows, unseenDone: new Map() } }))
    expect(withSession.all.find((s) => s.agentName === 'tab-pg1')?.state).toBe('idle')
    // No session id on the roster row: by agent name, as before.
    const byName = buildSessionsModel(input({ rows: [REVIEWER], activity: seed([act('tab-pg1', 'working')]) }))
    expect(byName.all.find((s) => s.agentName === 'tab-pg1')?.state).toBe('working')
  })

  it('guard: the state line is the state word only, never what the agent is doing', () => {
    const doing = { ...act('tab-pg1', 'working'), reason: 'tool_running' }
    const m = buildSessionsModel(input({ activity: seed([doing, act('tab-pg2', 'unverifiable'), act('p-website', 'waiting')]) }))
    const words = ['Working', 'Needs you', 'Monitoring', 'No update', 'Failed', 'Asleep', 'Ended']
    for (const s of m.all) expect(words.includes(s.stateText) || /^Idle( (<1m|\d+[mhd]))?$/.test(s.stateText), s.stateText).toBe(true)
    expect(JSON.stringify(m.all.map((s) => s.stateText))).not.toMatch(/tool|Running|Building the new pricing page/)
  })

  it('guard: with no activity row yet, the roster word is the first paint', () => {
    const m = buildSessionsModel(input())
    expect(m.all.find((s) => s.agentName === 'tab-pg1')?.state).toBe('working')
    expect(m.all.find((s) => s.agentName === 'tab-pg3')?.stateText).toBe('Idle 12m')
    expect(m.primary?.stateText).toBe('Idle 1m')
  })

  it('guard: Needs you is the daemon\'s activity row waiting, as on every agent row', () => {
    const byWaiting = buildSessionsModel(input({ activity: seed([act('tab-pg1', 'waiting')]) }))
    expect(byWaiting.all.find((s) => s.agentName === 'tab-pg1')?.state).toBe('needs-you')
    expect(byWaiting.all.find((s) => s.agentName === 'tab-pg1')?.stateText).toBe('Needs you')
    expect(byWaiting.needsYou).toBe(1)
  })

  it('a card waiting in its Thread is the waiting dot, never Needs you: the wait answered, the triangle goes', () => {
    // The prompt was answered (here or on another client): the daemon's row
    // is idle again. A card the agent also posted still waits in its Thread.
    const m = buildSessionsModel(
      input({ activity: seed([act('tab-pg2', 'idle')]), unread: (id) => (id === 'c-run' ? unread(id, { waiting: 1 }) : null) }),
    )
    const runner = m.all.find((s) => s.agentName === 'tab-pg2')!
    expect(runner.state).toBe('idle')
    expect(runner.stateText).not.toBe('Needs you')
    expect(runner.waitingCards).toBe(1)
    expect(m.needsYou).toBe(0)
  })

  it('once the activity view is in, the roster\'s first-paint "waiting" never outlasts it', () => {
    // The roster was read while the prompt was open; the session's activity
    // row has since gone. The daemon's view is the truth: nothing waits.
    const stale = { ...REVIEWER, state: 'waiting', sessionId: 's-gone' }
    const loaded = buildSessionsModel(input({ rows: [PRIMARY, stale], activity: { ...seed([]), supported: true } }))
    expect(loaded.all.find((s) => s.agentName === 'tab-pg1')?.state).toBe('idle')
    expect(loaded.needsYou).toBe(0)
    // Before the view is in (or on a server without it) the word still paints.
    const first = buildSessionsModel(input({ rows: [PRIMARY, stale] }))
    expect(first.all.find((s) => s.agentName === 'tab-pg1')?.state).toBe('needs-you')
    // Asleep is the roster's own (no live session), kept either way.
    const asleep = buildSessionsModel(input({ rows: [{ ...PRIMARY, state: 'asleep' }], activity: { ...seed([]), supported: true } }))
    expect(asleep.primary?.state).toBe('asleep')
  })

  it('guard: unread comes from the Thread conversation; muted is kept apart', () => {
    const m = buildSessionsModel(
      input({
        unread: (id) =>
          id === 'c-rev' ? unread(id, { unread: 4 }) : id === 'c-main' ? unread(id, { unread: 2, muted: true }) : null,
      }),
    )
    expect(m.all.find((s) => s.agentName === 'tab-pg1')).toMatchObject({ unread: 4, unreadMuted: false })
    expect(m.primary).toMatchObject({ unread: 2, unreadMuted: true })
    expect(m.all.find((s) => s.agentName === 'tab-pg2')?.unread).toBe(0)
  })

  it('guard: line 2 is the model as people say it, or a worktree\'s branch; never the tool\'s name', () => {
    const m = buildSessionsModel(
      input({ rows: [{ ...PRIMARY, model: 'claude-opus-5-5' }, { ...REVIEWER, model: 'claude-opus-5-5' }, { ...RUNNER, model: 'gpt-5.3-codex' }, DOCS, TREE] }),
    )
    const by = (n: string) => m.all.find((s) => s.agentName === n)
    expect(m.primary?.detail).toBe('Opus 5.5')
    expect(by('tab-pg1')?.detail).toBe('Opus 5.5')
    // An id without a friendly name shows as itself.
    expect(by('tab-pg2')?.detail).toBe('gpt-5.3-codex')
    // No model: no line 2 (the icon names the tool).
    expect(by('tab-pg3')?.detail).toBeNull()
    expect(by('tab-pg4')?.detail).toBe('fix/nav')
    for (const s of m.all) expect(s.detail ?? '').not.toMatch(/Claude|Codex|·/)
  })

  it('guard: the tool is the CLI, else the preset (for its icon)', () => {
    const m = buildSessionsModel(input({ rows: [PRIMARY, RUNNER, { ...DOCS, cli: null, preset: 'grok' }, { ...TREE, cli: null, preset: null }] }))
    const by = (n: string) => m.all.find((s) => s.agentName === n)
    expect(m.primary?.tool).toBe('claude')
    expect(by('tab-pg2')?.tool).toBe('codex')
    expect(by('tab-pg3')?.tool).toBe('grok')
    expect(by('tab-pg4')?.tool).toBeNull()
  })

  it('guard: rows carry no brief title or preview line', () => {
    const m = buildSessionsModel(input())
    for (const s of m.all) {
      expect(s).not.toHaveProperty('line3')
      expect(JSON.stringify(s)).not.toContain('Changelog draft is ready')
    }
  })

  it('guard: a row that left the roster reads Ended, after the live rows of its group', () => {
    const m = buildSessionsModel(input({ rows: [PRIMARY, RUNNER], ended: [REVIEWER], sidecars: { live: 1, cap: 8 } }))
    expect(m.sidecars.map((s) => [s.name, s.state])).toEqual([
      ['test-runner', 'idle'],
      ['reviewer', 'ended'],
    ])
    expect(m.sidecars[1].stateText).toBe('Ended')
  })

  it('guard: footer reads live of cap from the roster', () => {
    expect(buildSessionsModel(input()).footer).toBe('3 of 8 sidecars')
    expect(buildSessionsModel(input({ sidecars: { live: 1, cap: 8 } })).footer).toBe('1 of 8 sidecars')
    // guard: more running than the limit (it was lowered after they started) never reads '12 of 8'.
    expect(buildSessionsModel(input({ sidecars: { live: 12, cap: 8 } })).footer).toBe('12 sidecars (limit 8)')
    expect(buildSessionsModel(input({ sidecars: { live: 8, cap: 8 } })).footer).toBe('8 of 8 sidecars')
    expect(buildSessionsModel(input({ sidecars: { live: 1, cap: 1000 } })).footer).toBe('1 sidecar')
    expect(buildSessionsModel(input({ sidecars: { live: 12, cap: 1000 } })).footer).toBe('12 sidecars')
    expect(buildSessionsModel(input({ sidecars: null })).footer).toBeNull()
  })

  it('guard: a done-but-unseen turn marks its row', () => {
    const unseen = new Map<string, UnseenDone>([['s-tab-pg1', { at: NOW, agentName: 'tab-pg1', projectId: 'p-website', workspacePath: '/work/website' }]])
    const m = buildSessionsModel(input({ activity: { rows: new Map(), unseenDone: unseen } }))
    expect(m.all.find((s) => s.agentName === 'tab-pg1')?.unseen).toBe('done')
  })

  it('guard: no Primary row when the roster has none (asleep and not asked for)', () => {
    const m = buildSessionsModel(input({ rows: [REVIEWER] }))
    expect(m.primary).toBeNull()
    expect(m.sidecars).toHaveLength(1)
  })

  it('short ages', () => {
    expect(shortAge(30_000)).toBe('<1m')
    expect(shortAge(3 * 60_000)).toBe('3m')
    expect(shortAge(2 * 3_600_000 + 5)).toBe('2h')
    expect(shortAge(3 * 86_400_000)).toBe('3d')
  })
})
