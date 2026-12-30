// @vitest-environment jsdom
// Settings → Logs → Heartbeats: a missing or non-list reply shows the error
// card instead of crashing; pausing confirms or says why it didn't take;
// Recent runs filters to problems and opens a run to say why.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { clearSectionCache } from '../section-cache'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'

const h = vi.hoisted(() => ({
  invokes: {} as Record<string, unknown>,
  routes: {} as Record<string, unknown>,
  posts: [] as Array<[string, unknown]>,
  enableFails: null as string | null,
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => h.invokes[cmd] ?? null),
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => (route in h.routes ? h.routes[route] : null)),
  daemonCliPost: vi.fn(async () => ({ success: true })),
  daemonCliPostQuery: vi.fn(async (_scope: unknown, route: string, params: unknown) => {
    h.posts.push([route, params])
    if (h.enableFails) throw new Error(h.enableFails)
    return h.routes[`POST ${route}`] ?? {}
  }),
}))
vi.mock('@/kessel/server-scope', () => ({
  primaryScope: () => ({ serverSupports: () => true }),
  scopeMayWrite: () => true,
}))
vi.mock('@/stores/connect-host', () => ({
  // The Settings section cache keys its entries by server.
  activeHostKey: (a: unknown) => (a === 'local' ? 'local' : JSON.stringify(a)),
  useConnectHostStore: { getState: () => ({ activeHost: 'local' }) },
  // The settings store (through KeptPageContext) wires a host-change hook at load.
  onActiveHostChange: () => () => {},
}))
vi.mock('@/stores/tabs', () => ({ useTabsStore: {} }))
vi.mock('./HeartbeatsSection', () => ({ WakeupEditor: () => null }))
vi.mock('@/components/common/HeartbeatSessionPicker', () => ({
  HeartbeatSessionPicker: ({ ariaLabel }: { ariaLabel?: string }) => <button type="button" aria-label={ariaLabel}>Own session</button>,
  openHeartbeatTarget: vi.fn(),
}))
vi.mock('@/components/common/HeartbeatStatusLine', () => ({ HeartbeatStatusLine: () => null }))
vi.mock('@/hooks/useHeartbeatDueRefetch', () => ({ useHeartbeatDueRefetch: () => undefined }))
vi.mock('@/lib/heartbeat-delivery', () => ({
  applyDeliveryTarget: (r: unknown) => r,
  deriveDeliveryTarget: () => ({ mode: 'own' }),
  setHeartbeatSession: vi.fn(async () => undefined),
}))

import { PAUSED_TEXT, WakeSchedulerSection, describeDecision, explainRun, heldRunSettled, listReply, unrecordedStreak, waitedText } from './WakeSchedulerSection'
import { PRODUCT_NAME } from '@/lib/brand'

const ROW = {
  id: 'hb1',
  projectId: 'p1',
  projectName: 'atlas',
  projectPath: '/Users/alex/Projects/atlas',
  name: 'nightly-build',
  frequency: 'daily',
  specJson: '{"time":"02:00"}',
  wakeupPath: '/Users/alex/Projects/atlas/.k2/heartbeats/nightly-build/WAKEUP.md',
  enabled: true,
  lastFired: null,
  useWorkspaceSession: false,
  lastSessionId: null,
  consecutiveFailures: 0,
  disabledReason: null,
  scheduleError: null,
}
const fire = (id: number, decision: string, reason: string | null = null) => ({
  id,
  projectId: 'p1',
  projectName: 'atlas',
  agentName: null,
  scheduleName: 'nightly-build',
  firedAt: '2026-11-10T09:00:00.000Z',
  mode: 'heartbeat',
  decision,
  reason,
  durationMs: null,
})
const STATUS = {
  lastTickAt: '2026-11-10T09:00:00.000Z',
  staleSecs: 20,
  enabledCount: 1,
  transportInstalled: true,
  wakeMode: 'daemon',
  ticker: { intervalSecs: 60, lastTickAt: '2026-11-10T09:00:00.000Z', staleSecs: 20 },
}

beforeEach(() => {
  h.invokes = {}
  h.routes = {}
  h.posts = []
  h.enableFails = null
})
afterEach(() => cleanup())

// Each test starts with no section remembered from the one before.
afterEach(() => clearSectionCache())

describe('listReply / describeDecision', () => {
  it('passes a list through and refuses anything else', () => {
    expect(listReply([1, 2])).toEqual([1, 2])
    for (const bad of [null, undefined, {}, { error: 'x' }, 'text']) expect(() => listReply(bad)).toThrow()
  })

  it('says each decision in plain words and marks the problems', () => {
    expect(describeDecision('fired')).toEqual({ text: 'Ran', tone: 'ok' })
    expect(describeDecision('wakeup_file_missing')?.tone).toBe('problem')
    expect(describeDecision('skipped_busy')).toEqual({ text: 'Skipped: the agent was busy', tone: 'skip' })
    expect(describeDecision('skipped_new_thing')?.text).toBe('Skipped: new thing')
    // A missing or unreadable WAKEUP.md is a skip that K2 retries, never a pause.
    expect(describeDecision('skipped_wakeup_waiting')).toEqual({ text: `Skipped: its wakeup file was missing or unreadable; ${PRODUCT_NAME} retries`, tone: 'skip' })
    expect(describeDecision('wakeup_back')?.tone).toBe('ok')
  })

  it('explains a run’s reason in plain words with the next step, never the raw text', () => {
    expect(explainRun({ decision: 'error', reason: 'WAKEUP.md not found at .k2/heartbeats/nightly-build/WAKEUP.md' })).toEqual({
      text: 'Its instructions file is missing.',
      next: 'Edit its instructions to add them.',
      missingFile: true,
    })
    expect(explainRun({ decision: 'fired_catchup', reason: 'missed at 09:00 while the computer slept; fired 7h late' })?.text).toBe(
      'Ran 7 hours late because the computer was asleep.',
    )
    expect(explainRun({ decision: 'error', reason: 'the agent session exited before it answered' })?.text).toBe(
      'Failed: the agent’s chat closed before it answered.',
    )
    expect(explainRun({ decision: 'skipped_missed', reason: 'due while the computer slept; 14 hours late, so K2 skipped it' })?.next).toBe(
      'It runs again at its next time.',
    )
    expect(explainRun({ decision: 'fired', reason: null })).toBeNull()
  })
})

// S5a: the agent pane's run outcomes.
describe('the agent pane’s run outcomes', () => {
  const clock = (iso: string): string => ({ '2026-11-26T09:00:00+00:00': '9:00', '2026-11-26T09:07:00+00:00': '9:07', '2026-11-26T10:00:00+00:00': '10:00' })[iso] ?? `?${iso}`
  // The daemon reads its own clauses back (`run_detail::parse`); the
  // renderer gets only the values.
  const UNRECORDED = 'smart_launch: delivered (x); its lease was released or taken before it could be stamped, so no run is recorded for this wake'
  const unrec = (mail?: number) => ({ unrecorded: true, pendingNotices: mail ?? 0 })

  it('held: waiting for the agent, late; the detail names why', () => {
    expect(describeDecision('held')).toEqual({ text: 'Waiting for the agent', tone: 'late' })
    const held = (state: string) => ({ decision: 'held', reason: `the agent pane holds the wake prompt (${state}); fired once the agent takes it; session s` })
    expect(explainRun(held('starting'))?.text).toBe('Waiting for the agent to take it: it’s still opening.')
    expect(explainRun(held('waiting_in_turn'))?.text).toBe('Waiting for the agent to take it.')
    expect(explainRun({ decision: 'held', reason: 'the agent pane holds the wake prompt (starting) while it’s signing in' })?.text).toBe('Waiting for the agent to take it: it’s still opening.')
    // The held state is only queued, starting or waiting_in_turn.
    expect(explainRun({ decision: 'held', reason: 'the agent is signing in' })?.text).toBe('Waiting for the agent to take it.')
  })

  it('coalesced: ran late, never the raw words; the detail has the times', () => {
    expect(describeDecision('coalesced')).toEqual({ text: 'Ran late, so its next time was skipped', tone: 'late' })
    const reason = 'coalesced: the hold outlasted the interval (…)'
    const detail = { heldSince: '2026-11-26T08:55:00+00:00', slot: '2026-11-26T09:00:00+00:00', restartsAt: '2026-11-26T09:07:00+00:00' }
    const why = explainRun({ decision: 'coalesced', reason, detail }, { clock })
    expect(why?.text).toBe('It waited 12 min for the agent, and its 9:00 time passed meanwhile, so that one was skipped. The schedule restarts from 9:07.')
    expect(why?.text).not.toContain('coalesced')
    // No values (an older server, or a malformed clause): the words without them.
    for (const d of [null, undefined, {}, { heldSince: 'x', slot: 'y', restartsAt: 'z' }]) {
      expect(explainRun({ decision: 'coalesced', reason: 'coalesced: the hold outlasted the interval', detail: d })?.text).toBe(
        'It waited for the agent, and its next time passed meanwhile, so that one was skipped.',
      )
    }
    expect(waitedText(65 * 60_000)).toBe('1 h 05 min')
  })

  it('pane_failed: by the daemon’s kind, never the words, with the next step for a sign-in', () => {
    expect(describeDecision('pane_failed', 'x')).toEqual({ text: 'Failed: the agent didn’t take it', tone: 'problem' })
    // Words that say sign-in, closed and didn't start: only the kind counts.
    const words = 'The agent’s raw CLI was open, but K2 could not tell it from a sign-in; connection closed; did not start'
    const f = (paneFailure?: 'sign_in' | 'not_started' | 'closed' | 'other') => explainRun({ decision: 'pane_failed', reason: words, detail: paneFailure ? { paneFailure } : null })
    expect(f('not_started')?.text).toBe('Failed: the agent’s pane didn’t start.')
    expect(f('sign_in')).toEqual({
      text: 'Failed: the agent needs signing in.',
      next: 'Sign in on the agent’s tab, and the next time runs as usual.',
    })
    expect(f('closed')?.text).toBe('Failed: the agent closed before taking it.')
    expect(f('other')?.text).toBe('Failed: the agent didn’t take it.')
    expect(f()).toEqual({ text: 'Failed: the agent didn’t take it.' })
    // The counted failure of the occurrence that held the lease reads the same.
    const counted = { decision: 'error', reason: `the agent pane did not take the wake prompt: ${words}; pane failure: closed`, detail: { paneFailure: 'closed' as const } }
    expect(describeDecision(counted.decision, counted.reason, 1, counted.detail)?.text).toBe('Failed: the agent didn’t take it')
    expect(explainRun(counted)?.text).toBe('Failed: the agent closed before taking it.')
  })

  it('fired_by_pane is hidden: null, never the underscores-to-spaces default', () => {
    expect(describeDecision('fired_by_pane')).toBeNull()
  })

  it('an unrecorded fire: not counted, late; problem from the second in a row', () => {
    expect(describeDecision('error', UNRECORDED, 1, unrec())).toEqual({ text: 'Not counted: the agent didn’t confirm it', tone: 'late' })
    expect(describeDecision('error', UNRECORDED, 2, unrec())?.tone).toBe('problem')
    expect(describeDecision('error', 'something else broke')).toEqual({ text: 'Failed', tone: 'problem' })
    const run = (mail: number | undefined, ctx: object) => explainRun({ decision: 'error', reason: UNRECORDED, detail: unrec(mail) }, { clock, ...ctx })
    expect(run(2, { nextFireAt: '2026-11-26T10:00:00+00:00' })).toEqual({
      text: 'The agent was given this run but never confirmed it, so it isn’t counted and its mail stays waiting. The next time, 10:00, tries again.',
    })
    expect(run(1, { nextFireAt: null })?.text).toBe(
      'The agent was given this run but never confirmed it, so it isn’t counted and its mail stays waiting. It tries again when the schedule next runs.',
    )
    expect(run(undefined, { nextFireAt: '2026-11-26T10:00:00+00:00' })?.text).toBe(
      'The agent was given this run but never confirmed it, so it isn’t counted. The next time, 10:00, tries again.',
    )
    expect(run(undefined, {})?.text).toBe('The agent was given this run but never confirmed it, so it isn’t counted. It tries again when the schedule next runs.')
    expect(run(0, { repeats: 2 })?.next).toBe('This has happened 2 times in a row. Check the agent’s tab.')
    expect(run(0, { repeats: 1 })?.next).toBeUndefined()
    for (const r of [run(0, {}), run(3, {})]) expect(r?.text).not.toMatch(/Didn’t run|No run was recorded|FIRE_UNRECORDED/)
  })

  it('a held run that settled since is replaced by the newer row', () => {
    const row = (scheduleName: string, decision: string) => ({ projectId: 'p', scheduleName, decision })
    const fires = [row('a', 'fired'), row('b', 'fired_by_pane'), row('b', 'held'), row('a', 'held'), row('a', 'fired')]
    expect(fires.map((_, i) => heldRunSettled(fires, i))).toEqual([false, false, false, true, false])
  })

  it('counts unrecorded fires in a row per heartbeat, passing over hidden rows', () => {
    const row = (projectId: string, decision: string, detail: object | null = null) => ({ projectId, scheduleName: 'hb', decision, detail })
    const fires = [row('p', 'error', unrec()), row('q', 'fired'), row('p', 'fired_by_pane'), row('p', 'error', unrec()), row('p', 'fired'), row('p', 'error', unrec())]
    expect(fires.map((_, i) => unrecordedStreak(fires, i))).toEqual([2, 0, 0, 1, 0, 1])
  })
})

describe('WakeSchedulerSection', () => {
  it('null replies show the error cards with Try again instead of crashing', async () => {
    render(<WakeSchedulerSection />)
    await waitFor(() => expect(screen.getByText('Your heartbeats couldn’t load')).toBeTruthy())
    expect(screen.getByText('Recent runs couldn’t load')).toBeTruthy()
    expect(screen.getByText('The scheduler’s status couldn’t load')).toBeTruthy()
    // The page says what it couldn't read in its own words; a reply of the
    // wrong shape is never passed off as the server's reason.
    expect(screen.getByText(/couldn’t read the list of heartbeats on this server/)).toBeTruthy()
    expect(screen.queryByText(/The server said/)).toBeNull()
    expect(screen.queryByText(/reply wasn’t a list/)).toBeNull()
    expect(screen.queryByText('Something went wrong')).toBeNull()

    h.invokes.k2_heartbeat_list_all = [ROW]
    fireEvent.click(within(screen.getByTestId('heartbeats-list-error')).getByRole('button', { name: 'Try again' }))
    await waitFor(() => expect(screen.getByTestId('heartbeat-row-hb1')).toBeTruthy())
  })

  it('row buttons say what they do', async () => {
    h.invokes.k2_heartbeat_list_all = [ROW]
    h.invokes.k2_heartbeat_fires_list_all = []
    h.routes['heartbeat/scheduler-status'] = STATUS
    render(<WakeSchedulerSection />)
    const edit = await screen.findByRole('button', { name: 'Edit the instructions for nightly-build' })
    expect(edit.textContent).toBe('Edit instructions')
    expect(screen.queryByText('Edit wakeup')).toBeNull()
  })

  it('a row is two lines: the switch beside the text, the other controls under it', async () => {
    h.invokes.k2_heartbeat_list_all = [ROW]
    h.invokes.k2_heartbeat_fires_list_all = []
    h.routes['heartbeat/scheduler-status'] = STATUS
    render(<WakeSchedulerSection />)
    await screen.findByRole('button', { name: 'Edit the instructions for nightly-build' })
    const row = screen.getByTestId('heartbeat-row-hb1')
    const main = row.querySelector('[data-heartbeat-main]') as HTMLElement
    const actions = row.querySelector('[data-heartbeat-actions]') as HTMLElement
    expect(main.querySelector('[role="switch"]')).toBeTruthy()
    expect(main.querySelectorAll('button:not([role="switch"])').length).toBe(0)
    expect(actions.querySelector('[role="switch"]')).toBeNull()
    // The Runs in picker leads line 2.
    expect(actions.children.length).toBe(3)
    expect(actions.firstElementChild?.textContent).not.toMatch(/Open chat|Edit instructions/)
    expect(actions.textContent).toContain('Open chat')
    expect(actions.textContent).toContain('Edit instructions')
    // Line 2 comes after line 1 in the row.
    expect(main.compareDocumentPosition(actions) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  })

  it('an empty list says how to add one', async () => {
    h.invokes.k2_heartbeat_list_all = []
    h.invokes.k2_heartbeat_fires_list_all = []
    h.routes['heartbeat/scheduler-status'] = STATUS
    render(<WakeSchedulerSection />)
    await waitFor(() => expect(screen.getByText('No heartbeats yet')).toBeTruthy())
    expect(screen.getByText('No runs yet')).toBeTruthy()
    expect(screen.getByText('Checking every minute')).toBeTruthy()
  })

  it('pausing confirms in the row; a failed pause puts the switch back and says why', async () => {
    h.invokes.k2_heartbeat_list_all = [ROW]
    h.invokes.k2_heartbeat_fires_list_all = []
    h.routes['heartbeat/scheduler-status'] = STATUS
    render(<WakeSchedulerSection />)
    const sw = await screen.findByRole('switch', { name: 'Run nightly-build in atlas' })
    fireEvent.click(sw)
    await waitFor(() => expect(screen.getByText('Saved')).toBeTruthy())
    // One wording for paused, and no stray state word.
    expect(screen.getByText(PAUSED_TEXT)).toBeTruthy()
    expect(screen.getByTestId('heartbeat-row-hb1').textContent).not.toMatch(/\bdisabled\b/)
    expect(h.posts[0]).toEqual(['heartbeat/enable', { project: ROW.projectPath, name: 'nightly-build', enabled: false }])
    expect(sw.getAttribute('aria-checked')).toBe('false')

    h.enableFails = 'heartbeat is locked'
    fireEvent.click(sw)
    await waitFor(() => expect(screen.getByText('Not saved')).toBeTruthy())
    const alert = screen.getByRole('alert')
    expect(alert.textContent).toBe('Couldn’t resume nightly-build. Nothing changed; try again in a moment.The server said: heartbeat is locked.')
    expect(sw.getAttribute('aria-checked')).toBe('false')
  })

  it('a run the agent pane already recorded (fired_by_pane) has no row', async () => {
    h.invokes.k2_heartbeat_list_all = [ROW]
    h.invokes.k2_heartbeat_fires_list_all = [fire(3, 'fired_by_pane'), fire(2, 'held', 'the agent pane holds the wake prompt (starting); fired once the agent takes it'), fire(1, 'fired')]
    h.routes['heartbeat/scheduler-status'] = STATUS
    const { container } = render(<WakeSchedulerSection />)
    await waitFor(() => expect(container.querySelectorAll('[data-fire-row]').length).toBe(2))
    expect(container.textContent).not.toMatch(/fired by pane|fired_by_pane/)
    expect(container.textContent).toContain('Waiting for the agent to take it: it’s still opening.')
  })

  it('Problems shows only failed runs, and opening one shows why', async () => {
    h.invokes.k2_heartbeat_list_all = [ROW]
    h.invokes.k2_heartbeat_fires_list_all = [fire(2, 'error', 'WAKEUP.md not found'), fire(1, 'fired')]
    h.routes['heartbeat/scheduler-status'] = STATUS
    const { container } = render(<WakeSchedulerSection />)
    await waitFor(() => expect(container.querySelectorAll('[data-fire-row]').length).toBe(2))
    fireEvent.click(screen.getByRole('radio', { name: 'Problems (1)' }))
    const rows = container.querySelectorAll('[data-fire-row]')
    expect(rows.length).toBe(1)
    expect(rows[0]?.textContent).toContain('Its instructions file is missing.')
    expect(rows[0]?.textContent).toContain('Edit its instructions to add them.')
    expect(rows[0]?.textContent).not.toContain('WAKEUP.md')
    const toggle = rows[0]?.querySelector('button') as HTMLButtonElement
    fireEvent.click(toggle)
    expect(toggle.getAttribute('aria-expanded')).toBe('true')
    // The scheduler's own words only in the opened run, labelled.
    const details = container.querySelector('[data-fire-details]') as HTMLElement
    expect(details.textContent).toContain('Log line')
    expect(details.textContent).toContain('error: WAKEUP.md not found')
    expect(screen.getAllByRole('button', { name: 'Edit instructions' }).length).toBeGreaterThan(0)
  })
})

// A wake-when heartbeat (prd-heartbeat-when-v1; K2 Design §4): "Checks every
// 5m" under the name, the When line, the check's status in place of the
// heartbeat's, and the sheet's Check block with Try the check (dryRun=1).
describe('a wake-when heartbeat in Settings', () => {
  const WHEN_ROW = {
    ...ROW,
    id: 'hb2',
    name: 'new-mail',
    frequency: 'when',
    specJson: '{"frequency":"when"}',
    scheduleText: 'when its check finds something',
    waitReason: 'waiting_for_check',
    when: {
      command: './scripts/new-mail.sh',
      kind: 'file',
      job: 'new-mail.when',
      jobId: 'j1',
      schedule: 'every 5m',
      scheduleText: 'Checks every 5m',
      timeoutSecs: 60,
      cwd: '',
      cooldownSecs: 600,
      failAfter: 3,
      nextCheckAt: null,
      running: null,
      lastCheck: { at: new Date(Date.now() - 125_000).toISOString(), result: 'nothing', exitCode: 1, durationMs: 400, runId: 'r9' },
      lastFoundAt: null,
      lastWokeAt: null,
      cooldownUntil: null,
      held: null,
      failures: 0,
      failingSince: null,
      allJobsPaused: false,
      grants: [],
      stateFile: '',
      status: '',
    },
  }

  it('shows the check’s schedule, the When line and its status', async () => {
    h.invokes.k2_heartbeat_list_all = [WHEN_ROW]
    h.invokes.k2_heartbeat_fires_list_all = []
    h.routes['heartbeat/scheduler-status'] = STATUS
    render(<WakeSchedulerSection />)
    const row = await screen.findByTestId('heartbeat-row-hb2')
    // The check's schedule alone: it has no clock, so no zone.
    expect(within(row).getByText('Checks every 5m')).toBeTruthy()
    expect(row.querySelector('[data-heartbeat-when]')?.textContent).toBe('When ./scripts/new-mail.sh finds something')
    expect(row.querySelector('[data-heartbeat-when-status]')?.textContent).toBe('Checked 2m ago: nothing new')
  })

  it('the When line opens the sheet; Try the check posts dryRun=1 and shows the result', async () => {
    h.invokes.k2_heartbeat_list_all = [WHEN_ROW]
    h.invokes.k2_heartbeat_fires_list_all = []
    h.routes['heartbeat/scheduler-status'] = STATUS
    h.routes['jobs/show'] = { job: { id: 'j1', name: 'new-mail.when', runs: [] }, canManage: true, canPauseAll: true }
    h.routes['POST heartbeat/check'] = {
      ok: true,
      name: 'new-mail',
      job: 'new-mail.when',
      runId: 'r10',
      dryRun: true,
      result: 'nothing',
      exitCode: 1,
      durationMs: 400,
      bytes: null,
      found: null,
      failure: null,
      text: [],
    }
    render(<WakeSchedulerSection />)
    const row = await screen.findByTestId('heartbeat-row-hb2')
    fireEvent.click(within(row).getByText('./scripts/new-mail.sh'))
    const sheet = await screen.findByTestId('heartbeat-when-sheet')
    expect(within(sheet).getByText('in atlas · Checks every 5m')).toBeTruthy()
    fireEvent.click(await within(sheet).findByTestId('heartbeat-try-check'))
    await waitFor(() => expect(sheet.querySelector('[data-heartbeat-try="nothing"]')?.textContent).toBe('Nothing new (exit 1, 0.4s)'))
    expect(h.posts).toEqual([['heartbeat/check', { project: ROW.projectPath, name: 'new-mail', dryRun: 1 }]])
  })

  it('a Member reads the sheet with no Try button', async () => {
    h.invokes.k2_heartbeat_list_all = [WHEN_ROW]
    h.invokes.k2_heartbeat_fires_list_all = []
    h.routes['heartbeat/scheduler-status'] = STATUS
    h.routes['jobs/show'] = { job: { id: 'j1', name: 'new-mail.when', runs: [] }, canManage: false, canPauseAll: false }
    render(<WakeSchedulerSection />)
    const row = await screen.findByTestId('heartbeat-row-hb2')
    fireEvent.click(within(row).getByText('./scripts/new-mail.sh'))
    const sheet = await screen.findByTestId('heartbeat-when-sheet')
    await waitFor(() => expect(within(sheet).getByText('Not checked yet.')).toBeTruthy())
    expect(within(sheet).queryByTestId('heartbeat-try-check')).toBeNull()
    expect(within(sheet).getByText('Last result')).toBeTruthy()
  })
})

describe('a revisit', () => {
  it('paints the last list, runs and status at once, then reads each once more', async () => {
    const { invoke } = await import('@tauri-apps/api/core')
    const { daemonCliGet } = await import('@/lib/daemon-cli')
    h.invokes.k2_heartbeat_list_all = [ROW]
    h.invokes.k2_heartbeat_fires_list_all = [fire(1, 'fired')]
    h.routes['heartbeat/scheduler-status'] = STATUS
    const first = render(<WakeSchedulerSection />)
    expect(screen.getByTestId('heartbeats-list-loading')).toBeTruthy()
    await waitFor(() => expect(screen.getByTestId('heartbeat-row-hb1')).toBeTruthy())
    await waitFor(() => expect(screen.getByText('Checking every minute')).toBeTruthy())
    await waitFor(() => expect(screen.queryByTestId('heartbeats-runs-loading')).toBeNull())
    first.unmount()

    const listReads = (): number => vi.mocked(invoke).mock.calls.filter(([c]) => c === 'k2_heartbeat_list_all').length
    const statusReads = (): number =>
      vi.mocked(daemonCliGet).mock.calls.filter(([, r]) => r === 'heartbeat/scheduler-status').length
    const before = { list: listReads(), status: statusReads() }
    render(<WakeSchedulerSection />)
    for (const id of ['heartbeats-list-loading', 'heartbeats-status-loading', 'heartbeats-runs-loading']) {
      expect(screen.queryByTestId(id)).toBeNull()
    }
    expect(screen.getByTestId('heartbeat-row-hb1')).toBeTruthy()
    expect(screen.getByText('Checking every minute')).toBeTruthy()
    await waitFor(() => expect(listReads()).toBe(before.list + 1))
    await waitFor(() => expect(statusReads()).toBe(before.status + 1))
  })
})
