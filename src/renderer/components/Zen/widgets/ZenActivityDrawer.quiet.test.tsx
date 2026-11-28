// @vitest-environment jsdom
// S5b: an agent pane session's turn gone quiet past its window reads
// "Possibly stuck: no update in 2h 10m. It’s still running." on the owner's
// strip; a terminal session's quiet turn keeps the SDK's "No update in Nm".
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { coerceThreadTurn, type ThreadTurn } from '@/components/SessionView/overlayThread'
import { paneQuietLine } from '@/components/SessionView/threadStrip'
import { ZenActivityDrawer } from './ZenActivityDrawer'

const T0 = 1_800_000_000_000
const QUIET = 'Possibly stuck: no update in 2h 10m. It’s still running.'

function turn(fields: Record<string, unknown>): ThreadTurn {
  const t = coerceThreadTurn(
    {
      state: 'unverifiable',
      phase: 'stale',
      line: null,
      subagents: 0,
      background: 0,
      tally: {},
      end: null,
      rev: 1,
      serverNow: T0,
      turnId: 't1',
      startedAt: T0 - 3 * 3_600_000,
      phaseSince: T0 - 10 * 60_000,
      evidenceAt: T0 - 130 * 60_000,
      ...fields,
    },
    T0,
  )
  if (!t) throw new Error('fixture is not a turn')
  return t
}

afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

describe('an agent pane’s quiet turn', () => {
  it('reads "Possibly stuck" for a pane; a terminal keeps "No update"', () => {
    expect(paneQuietLine(turn({ pane: true }), T0)).toBe(QUIET)
    expect(paneQuietLine(turn({}), T0)).toBeNull()
    expect(paneQuietLine(turn({ pane: true, state: 'working', phase: 'working' }), T0)).toBeNull()
  })

  it('the strip draws it for a pane, and the SDK words for a terminal', () => {
    vi.useFakeTimers()
    vi.setSystemTime(T0)
    const pane = render(<ZenActivityDrawer turn={turn({ pane: true })} />)
    expect(pane.container.textContent).toContain(QUIET)
    cleanup()
    const term = render(<ZenActivityDrawer turn={turn({})} />)
    expect(term.container.textContent).toContain('No update in')
    expect(term.container.textContent).not.toContain('Possibly stuck')
  })
})
