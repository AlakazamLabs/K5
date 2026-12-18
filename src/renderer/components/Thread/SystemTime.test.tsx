// @vitest-environment jsdom
// Every K5 system line in a Thread says when, always visible, through one
// component: a lone notice, a card K5 posted, and what an answered or
// closed card says (choice, secret, handed-over secret, permission).
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'
import { ChoiceCard } from '@/components/SessionView/ChoiceCard'
import { SecretCardClosed } from '@/components/SessionView/SecretCardClosed'
import { HandoffCard } from '@/components/SessionView/HandoffCard'
import type { OverlayHandoff, OverlaySecret } from '@/components/SessionView/overlayThread'
import { useHoverTipsStore } from '@/stores/hover-tips'
import { CardOutcome, SystemTime } from './SystemTime'
import { SYSTEM_NOTICE_LABEL, ThreadSystemNoticeRow } from './ThreadSystemNotice'
import { noticeSpan, noticeTime, noticeTimeFull } from './noticeTime'

const NOW = new Date(2026, 11, 18, 16, 0).getTime() / 1000
const AT = new Date(2026, 11, 18, 14, 10, 7).getTime() / 1000
const YESTERDAY = AT - 86_400

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['Date'] })
  vi.setSystemTime(NOW * 1000)
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
  useHoverTipsStore.setState({ shown: true })
})

const times = (): HTMLElement[] => Array.from(document.querySelectorAll<HTMLElement>('[data-system-time]'))

describe('the one time', () => {
  it('shows the clock, the date when it isn’t today, a span with `until`; hover adds the rest', () => {
    render(
      <>
        <SystemTime at={AT} />
        <SystemTime at={YESTERDAY} nowSec={NOW} />
        <SystemTime at={AT} until={AT + 5700} lead=" · " />
      </>,
    )
    expect(times().map((t) => t.textContent)).toEqual([noticeTime(AT, NOW), noticeTime(YESTERDAY, NOW), noticeSpan(AT, AT + 5700, NOW)])
    expect(times()[0]!.title).toBe(noticeTimeFull(AT))
    expect(times()[2]!.title).toBe(`${noticeTimeFull(AT)} – ${noticeTimeFull(AT + 5700)}`)
    expect(times()[0]!.getAttribute('datetime')).toBe(new Date(AT * 1000).toISOString())
  })

  it('is there with hover tips off, and draws nothing (no separator) when there is no time', () => {
    useHoverTipsStore.setState({ shown: false })
    const { container } = render(
      <>
        <SystemTime at={AT} />
        <SystemTime at={null} lead=" · " />
      </>,
    )
    expect(container.textContent).toBe(noticeTime(AT, NOW))
    expect(times()[0]!.title).toBe('')
  })
})

describe('a time that can’t be right', () => {
  it('one end of a span missing or nonsense: the other end alone, label and hover', () => {
    for (const [at, until] of [[undefined, AT], [1e13, AT], [AT, null], [AT, Number.MAX_SAFE_INTEGER], [NOW * 1000, AT]] as const) {
      const { container, unmount } = render(<SystemTime at={at} until={until} nowSec={NOW} />)
      expect(container.textContent).toBe(noticeTime(AT, NOW))
      expect(times()[0]!.title).toBe(noticeTimeFull(AT))
      expect(times()[0]!.getAttribute('datetime')).toBe(new Date(AT * 1000).toISOString())
      unmount()
    }
  })

  it('a card or a notice with one still draws, without the time', () => {
    for (const bad of [1e13, Number.MAX_SAFE_INTEGER, NOW * 1000]) {
      const { container, unmount } = render(
        <>
          <CardOutcome says="Answered by ada" at={bad} nowSec={NOW} />
          <ThreadSystemNoticeRow notice={{ kind: 'info', code: 'job.added', text: 'job added.', actions: [] }} at={bad} nowSec={NOW} />
        </>,
      )
      expect(container.querySelector('[data-card-outcome]')!.textContent).toBe('Answered by ada')
      expect(container.querySelector('[data-notice-label]')!.textContent).toBe(SYSTEM_NOTICE_LABEL)
      unmount()
    }
  })

  it('the separator is drawn, never read out', () => {
    const { container } = render(<CardOutcome says="Saved by ada" at={AT} nowSec={NOW} />)
    expect(container.querySelector('[data-system-when] [aria-hidden="true"]')!.textContent).toBe('· ')
    expect(times()[0]!.closest('[aria-hidden="true"]')).toBeNull()
  })
})

describe('a closed card’s line', () => {
  it('the separator and the time are one piece that never breaks, after the only place a line may', () => {
    const { container } = render(<CardOutcome says="Saved by ada" at={AT} nowSec={NOW} />)
    const line = container.querySelector('[data-card-outcome]')!
    const piece = line.querySelector<HTMLElement>('[data-system-when]')!
    expect(piece.textContent).toBe(`· ${noticeTime(AT, NOW)}`)
    expect(piece.style.whiteSpace).toBe('nowrap')
    expect(piece.previousSibling!.textContent).toBe(' ')
    expect(line.textContent).toBe(`Saved by ada · ${noticeTime(AT, NOW)}`)
  })

  it('is regular weight on every card, with the reason after a colon', () => {
    const { container } = render(<CardOutcome says="Dismissed by ada" why="not needed" at={AT} nowSec={NOW} />)
    const line = container.querySelector<HTMLElement>('[data-card-outcome]')!
    expect(line.textContent).toBe(`Dismissed by ada: not needed · ${noticeTime(AT, NOW)}`)
    expect(line.style.fontWeight).toBe('400')
    expect(line.querySelector('.font-medium, .font-semibold, strong')).toBeNull()
  })
})

describe('where it stands', () => {
  const clock = noticeTime(AT, NOW)
  const shown = (testId: string): void => {
    const el = screen.getByTestId(testId)
    expect(el.textContent).toBe(clock)
    expect(el.hasAttribute('data-system-time')).toBe(true)
  }

  it('a lone notice, and who sent it again', () => {
    render(
      <ThreadSystemNoticeRow
        notice={{ kind: 'info', code: 'job.added', text: 'job **a** added.', actions: [] }}
        at={AT}
        nowSec={NOW}
      />,
    )
    shown('thread-system-notice-time')
    // It is part of the row's name for a screen reader.
    const row = screen.getByTestId('thread-system-notice')
    expect(row.getAttribute('aria-labelledby')!.split(' ').map((id) => document.getElementById(id)!.textContent)[0]).toBe(`${SYSTEM_NOTICE_LABEL} · ${clock}`)
    // Inside the chip, not out at the end of the rule.
    expect(screen.getByTestId('thread-system-notice-time').closest('[data-notice-label]')).not.toBeNull()
  })

  it('"Answered by …" and "Dismissed by …" on a choice card', () => {
    const base = { options: [], allowCustom: false, from: 'harbor', onPick: () => undefined }
    const { unmount } = render(<ChoiceCard {...base} status="answered" answer="Yes" answeredBy="ada" answeredAt={AT} nowSec={NOW} />)
    shown('thread-choice-answered-at')
    expect(screen.getByTestId('thread-choice-answered-by').textContent).toBe(`Answered by ada · ${clock}`)
    unmount()
    render(<ChoiceCard {...base} status="voided" closedAs="dismissed" answeredBy="ada" answeredAt={AT} nowSec={NOW} />)
    shown('thread-choice-answered-at')
  })

  it('a saved, refused or dismissed secret card', () => {
    const secret = (o: Partial<OverlaySecret>): OverlaySecret => ({ name: 'API_KEY', status: 'set', ...o }) as OverlaySecret
    for (const s of [secret({}), secret({ status: 'voided' }), secret({ status: 'voided', closedAs: 'dismissed' })]) {
      const { unmount } = render(<SecretCardClosed secret={s} answeredBy="ada" answeredAt={AT} agent="harbor" />)
      shown('thread-secret-answered-at')
      unmount()
    }
  })

  it('an accepted secret from another server', () => {
    const handoff = { name: 'API_KEY', from: 'tide::far.example', status: 'landed', deliveryId: 'd1' } as unknown as OverlayHandoff
    render(<HandoffCard handoff={handoff} answeredBy="ada" answeredAt={AT} nowSec={NOW} onDecide={async () => undefined} />)
    shown('thread-handoff-answered-at')
  })
})
