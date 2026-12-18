// When something K5 did or recorded in a Thread happened: the one time
// every system row and every answered card shows (0.47.7). Always visible,
// never behind a hover: the clock time in the person's own time zone, with
// the date when it isn't today (noticeTime.ts); hover adds the full date
// and the second. `until` makes it a span ("2:10 – 3:45 PM", a folded
// group). In the system pill's quiet text colour, so it never competes with
// the message. Draws nothing when there is no time.

import type { CSSProperties, JSX } from 'react'
import { useTip } from '@/lib/tip'
import { noticeInstant, noticeRange, noticeSpan, noticeTimeFull } from './noticeTime'

/** The time's colour: the same as the "K5 · system" pill's words, so it
 *  never competes with the message. */
export const SYSTEM_TIME_COLOR = 'var(--zen-text-muted, var(--thread-card-muted, var(--color-text-muted)))'

/** The separator and its time are one piece: they wrap together, so a time
 *  never stands alone on a line. Regular weight wherever it stands. */
const STYLE: CSSProperties = { color: SYSTEM_TIME_COLOR, whiteSpace: 'nowrap', fontVariantNumeric: 'tabular-nums', fontWeight: 400 }

export interface SystemTimeProps {
  /** When (unix seconds). */
  at: number | null | undefined
  /** The end of a span (unix seconds); left out: one time. */
  until?: number | null
  /** Now (unix seconds), for "is it today"; left out: this moment. */
  nowSec?: number
  /** Put before the time when there is one (" · "); it wraps with it. */
  lead?: string
  id?: string
  testId?: string
  style?: CSSProperties
}

export function SystemTime({ at, until, nowSec, lead, id, testId, style }: SystemTimeProps): JSX.Element | null {
  const tip = useTip()
  const now = nowSec ?? Math.floor(Date.now() / 1000)
  // Start and end, settled once: one that is missing or nonsense is left out.
  const { first, last } = noticeRange([at, until])
  if (first === undefined || last === undefined) return null
  const label = noticeSpan(first, last, now)
  const full = first === last ? noticeTimeFull(first) : `${noticeTimeFull(first)} – ${noticeTimeFull(last)}`
  return (
    <>
      {/* The only place a line may break is before the separator. */}
      {lead?.startsWith(' ') ? ' ' : null}
      <span data-system-when="" style={{ ...STYLE, ...style }}>
        {/* Drawn, not read out: nobody needs to hear "middle dot". */}
        {lead?.trim() ? <span aria-hidden="true">{lead.trimStart()}</span> : null}
        <time data-system-time="" data-testid={testId} id={id} dateTime={noticeInstant(first)} title={tip(full)}>
          {label}
        </time>
      </span>
    </>
  )
}

/** What a closed card says happened, on its own line: "Answered by ada ·
 *  4:05 PM", "Dismissed by ada: not needed · Dec 17, 4:05 PM". One look on
 *  every card: regular weight, muted. */
export function CardOutcome({
  says,
  why,
  at,
  nowSec,
  testId,
  timeTestId,
  className,
}: {
  /** "Answered by ada", "Dismissed by ada", "Saved by ada". */
  says: string
  why?: string | null
  at: number | null | undefined
  nowSec?: number
  testId?: string
  timeTestId?: string
  className?: string
}): JSX.Element {
  return (
    <div
      data-testid={testId}
      data-card-outcome=""
      className={`text-[10px] leading-relaxed ${className ?? ''}`}
      style={{ color: 'var(--thread-card-muted, var(--color-text-muted))', fontWeight: 400 }}
    >
      {says}
      {why ? `: ${why}` : null}
      <SystemTime at={at} nowSec={nowSec} lead=" · " testId={timeTestId} />
    </div>
  )
}
