// prd-daemon-activity-and-thread-working-v1 DA31 / RL14: every reason the
// daemon can send has copy, and the display labels read as RL14 says.
// The vocabulary comes from the daemon's own fixture (a Rust test writes
// it), so a reason added there without copy here fails. Fail loud.

import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'
import {
  DISPLAY_LABEL,
  OSC_HINT_COPY,
  REASON_COPY,
  activityLabel,
  activityTitle,
  isPossiblyStuck,
  minutesWithoutUpdate,
  oscHintCopy,
  possiblyStuckTooltip,
  quietFor,
} from './activity-copy'

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '../../..')
const REASONS: string[] = JSON.parse(
  readFileSync(join(ROOT, 'crates/k2-core/src/activity/fixtures/reasons.json'), 'utf8'),
)
const MIN = 60_000

describe('activity copy (DA31, RL14)', () => {
  it('the fixture is the daemon vocabulary', () => {
    expect(REASONS.length).toBeGreaterThanOrEqual(28)
    expect(REASONS).toContain('stale_no_evidence')
  })

  it('every daemon reason has copy, and no copy is for a reason the daemon dropped', () => {
    const missing = REASONS.filter((r) => typeof REASON_COPY[r] !== 'string' || REASON_COPY[r].length === 0)
    expect(missing).toEqual([])
    expect(Object.keys(REASON_COPY).sort()).toEqual([...REASONS].sort())
  })

  it('labels each display (RL14)', () => {
    expect(DISPLAY_LABEL).toEqual({
      working: 'working',
      monitoring: 'monitoring background tasks',
      waiting: 'needs you',
      unverifiable: 'no update',
      idle: 'idle',
    })
    expect(activityLabel({ display: 'waiting', evidenceAt: 0, staleSince: null }, 0)).toBe('needs you')
    // A prompt is never "no update": an old one nothing confirms says when
    // it last was.
    const at = new Date(5 * MIN).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
    const old = { display: 'waiting' as const, reason: 'waiting_permission', evidenceAt: 0, staleSince: 35 * MIN }
    expect(activityTitle(old, 90 * MIN)).toBe(`Needs you · Waiting for your permission, last confirmed at ${at}`)
    // Messages that have waited for half an hour are counted.
    expect(activityTitle({ ...old, messagesHeld: { count: 3, since: 0 } }, 90 * MIN)).toBe(`Needs you · Waiting for your permission, last confirmed at ${at} · 3 messages wait to be typed in`)
    expect(activityTitle({ ...old, staleSince: null, messagesHeld: { count: 1, since: 0 } }, 0)).toBe('Needs you · Waiting for your permission · 1 message waits to be typed in')
    expect(activityTitle({ ...old, staleSince: null, messagesHeld: null }, 0)).toBe('Needs you · Waiting for your permission')
  })

  it('unverifiable says how long nothing has been heard, from the last evidence', () => {
    const now = 100 * MIN
    expect(activityLabel({ display: 'unverifiable', evidenceAt: now - 34 * MIN, staleSince: now - 4 * MIN }, now)).toBe(
      'no update in 34m',
    )
    // No evidence time: back it out of staleSince (STALE_AFTER = 30 m).
    expect(minutesWithoutUpdate({ evidenceAt: null, staleSince: now - 4 * MIN }, now)).toBe(34)
    // The server clock skew is applied.
    expect(minutesWithoutUpdate({ evidenceAt: now - 34 * MIN, staleSince: null }, now, 2 * MIN)).toBe(36)
  })

  it('an agent pane gone quiet is possibly stuck; a terminal keeps "No update" (S5b)', () => {
    const now = 1000 * MIN
    const quiet = { display: 'unverifiable' as const, evidenceAt: now - 130 * MIN, staleSince: now - 10 * MIN, reason: 'stale_no_evidence' }
    expect(isPossiblyStuck({ ...quiet, evidenceSource: 'protocol' })).toBe(true)
    expect(isPossiblyStuck({ ...quiet, evidenceSource: 'hook' })).toBe(false)
    expect(isPossiblyStuck({ display: 'working', evidenceSource: 'protocol' })).toBe(false)
    expect(activityTitle({ ...quiet, evidenceSource: 'protocol' }, now)).toBe('Possibly stuck: no update in 2h 10m. It’s still running.')
    expect(activityTitle({ ...quiet, evidenceSource: 'transcript' }, now)).toBe('No update in 130m · Nothing heard from the agent for a while')
    expect([quietFor(45 * MIN), quietFor(125 * MIN), quietFor(0)]).toEqual(['45m', '2h 5m', '0m'])
    const at = new Date(2026, 10, 24, 9, 7).getTime()
    const time = new Date(at).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
    expect(possiblyStuckTooltip({ evidenceAt: at }, at + 130 * MIN)).toBe(`No update since ${time}. It’s still running.`)
    const day = new Date(at).toLocaleDateString([], { weekday: 'short' })
    expect(possiblyStuckTooltip({ evidenceAt: at }, at + 26 * 60 * MIN)).toBe(`No update since ${day} ${time}. It’s still running.`)
  })

  it('the tooltip is the label, then why', () => {
    expect(
      activityTitle({ display: 'monitoring', evidenceAt: 0, staleSince: null, reason: 'background_shell' }, 0),
    ).toBe('Monitoring background tasks · A background command is running')
  })

  it('OSC 7501: an idle row says what its terminal reports, marked unverified', () => {
    const idle = { display: 'idle' as const, evidenceAt: null, staleSince: null, reason: 'unconfirmed' }
    expect(oscHintCopy({ ...idle, oscHint: { state: 'waiting', kind: 'permission' } })).toBe('Terminal reports waiting')
    expect(oscHintCopy({ ...idle, oscHint: { state: 'working', progress: 40 } })).toBe('Terminal reports busy (40%)')
    expect(oscHintCopy({ ...idle, oscHint: null })).toBeNull()
    expect(oscHintCopy(idle)).toBeNull()
    expect(activityTitle({ ...idle, oscHint: { state: 'working' } }, 0)).toBe(
      'Idle · Not heard from since the server started · Terminal reports busy (unverified)',
    )
    expect(activityTitle(idle, 0)).toBe('Idle · Not heard from since the server started')
    // Never the verified words.
    for (const words of Object.values(OSC_HINT_COPY)) {
      expect(words.startsWith('Terminal reports')).toBe(true)
      expect(words.toLowerCase()).not.toContain('needs')
    }
  })

  it('OSC 7501: a row that is not idle ignores the hint', () => {
    const working = { display: 'working' as const, evidenceAt: 0, staleSince: null, reason: 'turn_running' }
    expect(oscHintCopy({ ...working, oscHint: { state: 'waiting' } })).toBeNull()
    expect(activityTitle({ ...working, oscHint: { state: 'waiting' } }, 0)).toBe('Working · Working on a turn')
  })
})
