// @vitest-environment jsdom
// S5a: an agent pane's stalled link reads "Reconnecting to this agent. It’s still working." on
// the owner's strip, in the warning colour (never red), says since when after a minute (with the
// day across midnight), and goes away with no line of its own when the link is back. The word
// "stalled" is never shown. A guest frame never carries the field, so a guest never sees it.
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { coerceThreadTurn, type ThreadTurn } from '@/components/SessionView/overlayThread'
import { RECONNECTING_SINCE_AFTER_MS, reconnectingClock, reconnectingLine } from '@/components/SessionView/threadStrip'
import { ZenActivityDrawer } from './ZenActivityDrawer'

const T0 = 1_800_000_000_000
const BASE = 'Reconnecting to this agent. It’s still working.'

function turn(fields: Record<string, unknown>, receivedAt = T0): ThreadTurn {
  const t = coerceThreadTurn(
    {
      state: 'working',
      phase: 'working',
      line: null,
      subagents: 0,
      background: 0,
      tally: {},
      end: null,
      rev: 1,
      serverNow: T0,
      turnId: 't1',
      startedAt: T0 - 8_000,
      phaseSince: T0 - 3_000,
      ...fields,
    },
    receivedAt,
  )
  if (!t) throw new Error('fixture is not a turn')
  return t
}

afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

describe('the stalled link line', () => {
  it('under a minute: the plain line; then the time it went quiet', () => {
    const t = turn({ linkStalledSince: T0 - 5_000 })
    expect(t.linkStalledSince).toBe(T0 - 5_000)
    expect(reconnectingLine(t, T0, () => '9:07')).toBe(BASE)
    const later = T0 - 5_000 + RECONNECTING_SINCE_AFTER_MS
    expect(reconnectingLine(t, later, () => '9:07')).toBe('Reconnecting to this agent since 9:07. It’s still working.')
  })

  it('the time is local and short; across midnight it adds the day', () => {
    const since = new Date(2026, 10, 24, 9, 7).getTime() // a Tuesday, local time
    const sameDay = new Date(2026, 10, 24, 11, 0).getTime()
    const nextDay = new Date(2026, 10, 25, 0, 30).getTime()
    const time = new Date(since).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
    const day = new Date(since).toLocaleDateString([], { weekday: 'short' })
    expect(reconnectingClock(since, sameDay)).toBe(time)
    expect(reconnectingClock(since, nextDay)).toBe(`${day} ${time}`)
    expect(time).toMatch(/9:07/)
    const t = turn({ linkStalledSince: since, serverNow: nextDay }, nextDay)
    expect(reconnectingLine(t, nextDay)).toBe(`Reconnecting to this agent since ${day} ${time}. It’s still working.`)
  })

  it('is absent with no stall, once back, and once the turn ended', () => {
    expect(reconnectingLine(turn({}), T0)).toBeNull()
    expect(reconnectingLine(turn({ linkStalledSince: null }), T0)).toBeNull()
    expect(reconnectingLine(turn({ linkStalledSince: T0 - 1, end: { reason: 'done', detail: null, at: T0 } }), T0)).toBeNull()
  })

  it('shows on the strip in the warning colour, never the word stalled or red', () => {
    vi.useFakeTimers()
    vi.setSystemTime(T0)
    const { container, rerender } = render(<ZenActivityDrawer turn={turn({ linkStalledSince: T0 - 5_000 })} />)
    const line = container.querySelector<HTMLElement>('[data-zen-drawer-reconnecting]')
    expect(line?.textContent).toBe(BASE)
    expect(line?.style.color).toContain('warn')
    expect(line?.style.color).not.toMatch(/error|red/)
    expect(container.textContent?.toLowerCase()).not.toContain('stalled')
    rerender(<ZenActivityDrawer turn={turn({ linkStalledSince: null, rev: 2 })} />)
    expect(container.querySelector('[data-zen-drawer-reconnecting]')).toBeNull()
    expect(container.textContent).not.toContain('Reconnecting')
  })
})
