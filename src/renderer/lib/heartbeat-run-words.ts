// A heartbeat run's words (S5a), in one place for every run list: Settings
// → Heartbeats, a workspace's Run history and the Thread input panel read
// the same. The daemon's own words stay in an opened run's log line; these
// are what a person reads.
import { PRODUCT_NAME } from '@/lib/brand'

/** A run's values (the daemon's `heartbeats::run_detail::RunDetail`). */
export interface RunDetail {
  heldSince?: string
  slot?: string
  restartsAt?: string
  pendingNotices?: number
  unrecorded?: boolean
  /** The agent pane didn't take it: why (the daemon's `PaneFailure`). */
  paneFailure?: 'sign_in' | 'not_started' | 'closed' | 'other'
}

/** The fields the run words read; every run list's row has them. */
export interface RunFire {
  decision: string
  reason?: string | null
  detail?: RunDetail | null
  projectId?: string | null
  scheduleName?: string | null
}

export type Tone = 'ok' | 'late' | 'problem' | 'skip'

// ── The agent pane's run outcomes (S5a) ──────────────
// The daemon's own words stay in the opened run's Log line; these are what
// a person reads.

/** A counted failure of a wake the agent pane held (`record_fire_failure`). */
const PANE_DID_NOT_TAKE = 'the agent pane did not take the wake prompt'

/** An unrecorded fire: the daemon's detail says so. */
export function isUnrecordedFire(fire: { decision: string; detail?: RunDetail | null }): boolean {
  return fire.decision === 'error' && fire.detail?.unrecorded === true
}

/** A wake the agent pane held that then failed before the agent took it. */
function isPaneFailure(fire: { decision: string; reason?: string | null; detail?: RunDetail | null }): boolean {
  if (fire.decision === 'pane_failed' || (fire.decision === 'error' && fire.detail?.paneFailure)) return true
  return fire.decision === 'error' && (fire.reason ?? '').startsWith(PANE_DID_NOT_TAKE)
}

/** "9:07" for a run log time. */
export function runClock(iso: string): string {
  const t = Date.parse(iso)
  if (!Number.isFinite(t)) return iso
  return new Date(t).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
}

/** "12 min", "1 h 05 min". */
export function waitedText(ms: number): string {
  const min = Math.max(1, Math.round(ms / 60_000))
  if (min < 60) return `${min} min`
  const h = Math.floor(min / 60)
  const m = min % 60
  return m ? `${h} h ${String(m).padStart(2, '0')} min` : `${h} h`
}

/** What to say for a run, and its tone; null for a row nobody reads (the
 *  agent pane already recorded the run: `fired_by_pane`). `reason` tells an
 *  unrecorded fire from another error; `repeats` is how many unrecorded
 *  fires of the same heartbeat are in a row up to this one (the second is a
 *  problem). */
export function describeDecision(decision: string, reason?: string | null, repeats = 1, detail?: RunDetail | null): { text: string; tone: Tone } | null {
  if (isUnrecordedFire({ decision, detail })) {
    return { text: 'Not counted: the agent didn’t confirm it', tone: repeats >= 2 ? 'problem' : 'late' }
  }
  if (isPaneFailure({ decision, reason, detail })) return { text: 'Failed: the agent didn’t take it', tone: 'problem' }
  switch (decision) {
    case 'fired_by_pane':
      return null
    case 'held':
      return { text: 'Waiting for the agent', tone: 'late' }
    case 'coalesced':
      return { text: 'Ran late, so its next time was skipped', tone: 'late' }
    case 'fired':
      return { text: 'Ran', tone: 'ok' }
    case 'fired_catchup':
      return { text: 'Ran late, catching up a missed time', tone: 'late' }
    case 'error':
      return { text: 'Failed', tone: 'problem' }
    case 'wakeup_file_missing':
      return { text: 'Failed: its wakeup file is missing', tone: 'problem' }
    case 'schedule_invalid':
      return { text: 'Failed: its schedule isn’t valid', tone: 'problem' }
    case 'auto_disabled':
    case 'auto_disabled_failing':
      return { text: `Paused by ${PRODUCT_NAME} after failing several times`, tone: 'problem' }
    case 'tick_gap':
      return { text: `Missed: ${PRODUCT_NAME} wasn’t checking then`, tone: 'problem' }
    case 'skipped_missed':
      return { text: 'Skipped: more than 12 hours late', tone: 'problem' }
    case 'not_due':
      return { text: 'Not due yet', tone: 'skip' }
    case 'wakeup_notice':
      return { text: 'Told the workspace its wakeup file is missing', tone: 'problem' }
    case 'wakeup_back':
      return { text: 'Its wakeup file is back', tone: 'ok' }
  }
  const SKIPS: Record<string, string> = {
    skipped_locked: 'another check was already running',
    skipped_already_fired: 'it already ran for this time',
    skipped_overlap: 'its last run was still going',
    skipped_archived: 'the workspace is archived',
    skipped_user_session: 'you were using its chat',
    skipped_quality_gate: 'held back by a quality check',
    skipped_no_primary: 'there was no agent to wake',
    skipped_empty: 'its wakeup file is empty',
    skipped_custom_timing: 'it wasn’t its time yet',
    skipped_busy: 'the agent was busy',
    skipped_wakeup_waiting: `its wakeup file was missing or unreadable; ${PRODUCT_NAME} retries`,
    skipped_wakeup_unavailable: `its wakeup file was missing or unreadable; ${PRODUCT_NAME} retries`,
  }
  if (decision.startsWith('skipped_')) {
    return { text: `Skipped: ${SKIPS[decision] ?? decision.slice('skipped_'.length).replace(/_/g, ' ')}`, tone: 'skip' }
  }
  return { text: decision.replace(/_/g, ' '), tone: 'skip' }
}

/** What `explainRun` may read beside the run itself: the heartbeat's next
 *  time, how many unrecorded fires are in a row, the clock's format. */
export interface RunContext {
  nextFireAt?: string | null
  repeats?: number
  clock?: (iso: string) => string
}

/** The agent pane's outcomes (S5a), or null for any other run. */
function explainPaneRun(fire: RunFire, ctx: RunContext): { text: string; next?: string } | null {
  const reason = (fire.reason ?? '').trim()
  const clock = ctx.clock ?? runClock
  if (fire.decision === 'held') {
    if (/\(starting\)/.test(reason)) return { text: 'Waiting for the agent to take it: it’s still opening.' }
    return { text: 'Waiting for the agent to take it.' }
  }
  if (fire.decision === 'coalesced') {
    const d = fire.detail
    const held = d?.heldSince ? Date.parse(d.heldSince) : NaN
    const restart = d?.restartsAt ? Date.parse(d.restartsAt) : NaN
    if (d?.slot && d.restartsAt && Number.isFinite(held) && Number.isFinite(restart) && Number.isFinite(Date.parse(d.slot))) {
      return {
        text: `It waited ${waitedText(restart - held)} for the agent, and its ${clock(d.slot)} time passed meanwhile, so that one was skipped. The schedule restarts from ${clock(d.restartsAt)}.`,
      }
    }
    // A row with no values (an older server): the words without them.
    return { text: 'It waited for the agent, and its next time passed meanwhile, so that one was skipped.' }
  }
  if (isPaneFailure(fire)) {
    // The daemon names the kind; the words are never read.
    switch (fire.detail?.paneFailure) {
      case 'sign_in':
        return { text: 'Failed: the agent needs signing in.', next: 'Sign in on the agent’s tab, and the next time runs as usual.' }
      case 'not_started':
        return { text: 'Failed: the agent’s pane didn’t start.' }
      case 'closed':
        return { text: 'Failed: the agent closed before taking it.' }
      default:
        return { text: 'Failed: the agent didn’t take it.' }
    }
  }
  if (isUnrecordedFire(fire)) {
    const mail = fire.detail?.pendingNotices ?? 0
    const waiting = mail > 0 ? ' and its mail stays waiting' : ''
    const again = ctx.nextFireAt ? ` The next time, ${clock(ctx.nextFireAt)}, tries again.` : ' It tries again when the schedule next runs.'
    const text = `The agent was given this run but never confirmed it, so it isn’t counted${waiting}.${again}`
    const repeats = ctx.repeats ?? 1
    return repeats >= 2 ? { text, next: `This has happened ${repeats} times in a row. Check the agent’s tab.` } : { text }
  }
  return null
}

/** How many unrecorded fires of `fires[i]`'s heartbeat are in a row,
 *  counting it and the older runs right after it (the list is newest
 *  first; rows nobody reads are passed over). 0 for any other run. */
export function unrecordedStreak(fires: readonly RunFire[], i: number): number {
  const me = fires[i]
  if (!me || !isUnrecordedFire(me)) return 0
  let n = 0
  for (const f of fires.slice(i)) {
    if (f.projectId !== me.projectId || f.scheduleName !== me.scheduleName) continue
    if (f.decision === 'fired_by_pane') continue
    if (!isUnrecordedFire(f)) break
    n += 1
  }
  return n
}

/** A `held` run that has settled since: a newer run of the same heartbeat
 *  (Ran, Ran late or Failed) is listed after it. The row updates
 *  in place, so a held run never stays held in the history. */
export function heldRunSettled(fires: readonly RunFire[], i: number): boolean {
  const me = fires[i]
  if (!me || me.decision !== 'held') return false
  return fires.slice(0, i).some((f) => f.projectId === me.projectId && f.scheduleName === me.scheduleName && f.decision !== 'held' && f.decision !== 'fired_by_pane')
}

/** A run's reason in plain words, with the next step where there is one.
 *  The scheduler's own words stay in the opened run. */
export function explainRun(fire: RunFire, ctx: RunContext = {}): { text: string; next?: string; missingFile?: boolean } | null {
  const pane = explainPaneRun(fire, ctx)
  if (pane) return pane
  const reason = (fire.reason ?? '').trim()
  const hours = /(\d+)\s*h(?:ours?)?\s+late/i.exec(reason)?.[1]
  const late = hours ? `${hours} ${hours === '1' ? 'hour' : 'hours'} late` : 'late'
  const slept = /slept|sleep|asleep/i.test(reason)
  if (fire.decision === 'wakeup_file_missing' || /WAKEUP\.md (not found|missing)|wakeup file is missing/i.test(reason))
    return { text: 'Its instructions file is missing.', next: 'Edit its instructions to add them.', missingFile: true }
  if (fire.decision === 'skipped_empty' || /WAKEUP\.md is empty/i.test(reason))
    return { text: 'Its instructions file is empty.', next: 'Edit its instructions to add some.', missingFile: true }
  if (fire.decision === 'fired_catchup')
    return { text: `Ran ${late}${slept ? ' because the computer was asleep' : ''}.` }
  if (fire.decision === 'skipped_missed')
    return { text: `Skipped: it was due while the computer ${slept ? 'was asleep' : 'was off'} and is more than 12 hours late.`, next: 'It runs again at its next time.' }
  if (/session exited|exited before/i.test(reason))
    return { text: 'Failed: the agent’s chat closed before it answered.', next: 'It tries again at its next time. If it keeps failing, open its chat to see why.' }
  if (fire.decision === 'skipped_busy')
    return { text: reason ? `Skipped: ${reason.replace(/[.\s]+$/, '')}.` : 'Skipped: the agent was busy.', next: 'It runs again at its next time.' }
  return null
}

/** A run as a list shows it: its words, its tone and what explains it. */
export interface DescribedRun<F extends RunFire> {
  fire: F
  repeats: number
  d: { text: string; tone: Tone }
  why: { text: string; next?: string; missingFile?: boolean } | null
}

/** Every run list's rows, from the fires list as the daemon sends it
 *  (newest first): a row nobody reads (`fired_by_pane`) and a held run that
 *  has settled since are left out; an unrecorded fire's tone counts how
 *  many are in a row. `nextFireAt` gives a run's heartbeat's next time. */
export function describeRuns<F extends RunFire>(fires: readonly F[], nextFireAt?: (f: F) => string | null | undefined, clock?: (iso: string) => string): DescribedRun<F>[] {
  const out: DescribedRun<F>[] = []
  fires.forEach((fire, i) => {
    if (heldRunSettled(fires, i)) return
    const repeats = unrecordedStreak(fires, i)
    const d = describeDecision(fire.decision, fire.reason, repeats, fire.detail)
    if (!d) return
    const why = explainRun(fire, { nextFireAt: nextFireAt?.(fire) ?? null, repeats, ...(clock ? { clock } : {}) })
    out.push({ fire, repeats, d, why })
  })
  return out
}

/** A run's explanation as one line (its next step after it), or null. */
export function runWhyLine(why: DescribedRun<RunFire>['why']): string | null {
  if (!why) return null
  return why.next ? `${why.text} ${why.next}` : why.text
}
