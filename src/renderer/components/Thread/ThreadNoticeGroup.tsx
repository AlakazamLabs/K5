// A folded run of K2 notices in the desktop Thread (noticeGroups.ts decides
// which): one row in the notice look that opens to show its members (0.47.7;
// the Companion app draws the same).
//
//   - Today's notice look: "K2 · system" between hairline rules, the words
//     in the secondary colour. The count is weight 500 in the primary
//     colour, the names bold, and neither a name nor "and N more" breaks
//     inside. At most two balanced lines (three in a narrow Thread).
//   - The head: the chip says when they happened ("K5 · system · 2:10 –
//     3:45 PM", SystemTime) and stays centred (a 1fr auto 1fr grid); on
//     the right, a chevron and Show / Hide. In a narrow Thread (a phone)
//     the chip goes left, so it keeps its room.
//   - One button: aria-expanded, aria-controls (the members' group, with
//     the same label), the Thread's k2-focus ring, a wash on hover.
//   - Open: the members, drawn as today's rows, indented behind a 1px guide
//     rule. Closed, they stay in the list but hidden (a fold, as "See
//     more" is): a search hit or a `#N` jump inside sends `k2-fold-reveal`
//     and the group opens first, so the row is there to scroll to and
//     highlight.
//   - Unread members: the 6px accent dot on the count (square in Terminal).
//   - Open or closed lasts while this Thread is open (the list's fold
//     memory), never saved. A group starts closed.

import { memo, useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type JSX, type ReactNode } from 'react'
import { ChevronDownIcon } from 'lucide-react'
import { APP_LOGO } from '@/lib/app-logo'
import { CHAMFER_SCOPE } from './chamfer'
import { FOLD_REVEAL_EVENT, openOnReveal, useFoldHost } from './MessageFold'
import { SYSTEM_NOTICE_LABEL, SYSTEM_NOTICE_TONE } from './ThreadSystemNotice'
import { groupAriaLabel, groupWords, type NoticeFamily } from './noticeGroups'
import { noticeRange, noticeSpan } from './noticeTime'
import { SYSTEM_TIME_COLOR, SystemTime } from './SystemTime'
import type { SystemNotice } from './systemNotice'

const GROUP = '[data-notice-group]'
const BUTTON = `${GROUP} > [data-notice-group-button]`

/** The group row's look (on top of THREAD_SYSTEM_NOTICE_CSS, whose row
 *  rules the button wears). */
export const THREAD_NOTICE_GROUP_CSS = `
${GROUP} { container-type: inline-size; box-sizing: border-box; display: flex; flex-direction: column; width: 100%; max-width: min(100%, 600px); margin: 0 auto; min-width: 0; }
${BUTTON} { appearance: none; border: 0; background: transparent; font: inherit; padding: 2px 0 3px; cursor: pointer; transition: background-color var(--motion-duration-fast, 120ms) var(--motion-ease-standard, ease); }
${BUTTON}:hover { background: var(--color-wash-1); }
${BUTTON} [data-notice-head][data-notice-grid] { display: grid; grid-template-columns: minmax(min-content, 1fr) auto minmax(min-content, 1fr); }
${BUTTON} [data-notice-rside] { display: flex; align-items: center; gap: 10px; min-width: 0; }
${BUTTON} [data-system-when] { white-space: nowrap; }
${GROUP} [data-notice-meta] { flex: 0 0 auto; display: inline-flex; align-items: center; gap: 3px; font-size: var(--zen-type-sm, 11px); line-height: 16px; color: ${SYSTEM_TIME_COLOR}; white-space: nowrap; }
${GROUP} [data-notice-chevron] { width: 12px; height: 12px; transition: transform var(--motion-duration-medium, 160ms) var(--motion-ease-standard, cubic-bezier(0.22, 1, 0.36, 1)); }
${GROUP}[data-open] [data-notice-chevron] { transform: rotate(180deg); }
${GROUP} [data-notice-group-words] { overflow-wrap: normal; }
${GROUP} [data-notice-sum] { display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; overflow: hidden; text-wrap: balance; }
${GROUP} [data-notice-count] { font-weight: 500; color: var(--zen-text); }
${GROUP} [data-notice-sum] strong, ${GROUP} [data-notice-more] { white-space: nowrap; }
${GROUP} [data-notice-unread] { display: inline-block; width: 6px; height: 6px; border-radius: var(--zen-pill-radius, var(--radius-pill)); background: var(--zen-accent); margin: 0 6px 2px 0; vertical-align: middle; }
${GROUP} > [data-notice-group-members] { display: none; flex-direction: column; gap: 10px; margin: 6px 0 4px 14px; padding-left: 14px; border-left: 1px solid var(--zen-border); min-width: 0; }
${GROUP}[data-open] > [data-notice-group-members] { display: flex; }
${GROUP} > [data-notice-group-members] [data-thread-system-notice] { margin: 0; max-width: 100%; }
${CHAMFER_SCOPE} ${GROUP} [data-notice-unread] { border-radius: 0; }
@container (max-width: 440px) {
  ${BUTTON} [data-notice-head][data-notice-grid] { grid-template-columns: minmax(0, auto) minmax(min-content, 1fr); }
  ${BUTTON} [data-notice-head] > [data-notice-rule] { display: none; }
  ${BUTTON} [data-notice-label] { min-width: 0; }
  ${BUTTON} [data-system-when] { white-space: normal; }
  ${GROUP} > [data-notice-group-members] { margin-left: 4px; padding-left: 10px; }
  ${GROUP} [data-notice-sum] { -webkit-line-clamp: 3; }
}
@media (prefers-reduced-motion: reduce) {
  ${GROUP} [data-notice-chevron], ${BUTTON} { transition: none; }
}
`

/** In the chip the span is the label's own colour; the stylesheet decides
 *  its wrapping (a span over two days may wrap in a narrow Thread). */
const PILL_SPAN_STYLE = { color: 'inherit', whiteSpace: undefined } as const

export const ThreadNoticeGroup = memo(function ThreadNoticeGroup({
  groupKey,
  family,
  notices,
  times,
  nowSec,
  unread,
  still,
  children,
}: {
  /** The group's row key (`noticeGroupKey`: its first member's id, stable
   *  while it grows). Its open state is kept by it. */
  groupKey: string
  family: NoticeFamily
  notices: readonly SystemNotice[]
  /** When each member was posted (unix seconds). */
  times: readonly (number | null | undefined)[]
  nowSec: number
  /** It holds unread notices: the dot on the count. */
  unread: boolean
  /** Drawn again by the render window: no message-in animation. */
  still?: boolean
  /** The member rows, oldest first. */
  children: ReactNode
}): JSX.Element {
  const host = useFoldHost()
  const [open, setOpenState] = useState(() => host?.open.has(groupKey) ?? false)
  const openRef = useRef(open)
  openRef.current = open
  const { first, last } = noticeRange(times)
  const span = noticeSpan(first, last, nowSec)
  const words = useMemo(() => groupWords(family, notices), [family, notices])
  const kids = `${useId()}-members`
  const setOpen = useCallback(
    (next: boolean) => {
      if (next) {
        // Opening grows the list under the row: sticking to the newest
        // would carry the row away from the reader.
        host?.unfollow()
        host?.open.add(groupKey)
      } else host?.open.delete(groupKey)
      setOpenState(next)
    },
    [host, groupKey],
  )
  // Folding back at the newest follows again (as "See less").
  const closedAt = useRef(false)
  useEffect(() => {
    if (!closedAt.current) return
    closedAt.current = false
    host?.refollow?.()
  }, [open, host])
  // A search hit or a jump to a member: open, so the row is there to scroll
  // to. A layout effect: a jump to a member that wasn't drawn asks in the
  // very commit that draws this group.
  const membersRef = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    const el = membersRef.current
    if (!el) return
    const onReveal = (e: Event): void => {
      e.stopPropagation()
      if (!openRef.current) openOnReveal(e, () => setOpen(true))
    }
    el.addEventListener(FOLD_REVEAL_EVENT, onReveal)
    return () => el.removeEventListener(FOLD_REVEAL_EVENT, onReveal)
  }, [setOpen])
  const verb = open ? 'Hide' : 'Show'
  return (
    <div
      data-zen-message={groupKey}
      data-notice-group=""
      data-testid="thread-notice-group"
      data-open={open ? '' : undefined}
      data-zen-message-still={still ? '' : undefined}
    >
      <button
        type="button"
        className="k2-focus"
        data-notice-group-button=""
        data-thread-system-notice=""
        data-notice-kind="info"
        data-notice-look="rules"
        data-testid="thread-notice-group-button"
        aria-expanded={open}
        aria-controls={kids}
        aria-label={groupAriaLabel(words, open, unread, span)}
        style={{ ['--notice-tone' as string]: SYSTEM_NOTICE_TONE.info }}
        onClick={() => {
          if (open) closedAt.current = true
          setOpen(!open)
        }}
      >
        <span data-notice-head="" data-notice-grid="" aria-hidden="true">
          <span data-notice-rule="" />
          <span data-notice-label="">
            <img data-notice-mark="" src={APP_LOGO} alt="" draggable={false} />
            <span>
              {SYSTEM_NOTICE_LABEL}
              <SystemTime at={first} until={last} nowSec={nowSec} lead=" · " testId="thread-notice-group-time" style={PILL_SPAN_STYLE} />
            </span>
          </span>
          <span data-notice-rside="">
            <span data-notice-rule="" />
            <span data-notice-meta="">
              <ChevronDownIcon data-notice-chevron="" aria-hidden="true" strokeWidth={2.25} />
              <span data-testid="thread-notice-group-verb">{verb}</span>
            </span>
          </span>
        </span>
        <span data-notice-body="" data-notice-group-words="" aria-hidden="true">
          <span data-notice-sum="" data-testid="thread-notice-group-words">
            {unread ? <span data-notice-unread="" data-testid="thread-notice-group-unread" /> : null}
            <span data-notice-count="" data-testid="thread-notice-group-count">
              {words.count}
            </span>
            {words.by ? ` by ${words.by}` : null}
            {words.names.length ? ': ' : null}
            {words.names.map((name, i) => (
              <span key={`${i}-${name}`}>
                {i === 0 ? null : i === words.names.length - 1 && !words.more ? ' and ' : ', '}
                <strong>{name}</strong>
              </span>
            ))}
            {words.more ? <span data-notice-more=""> and {words.more} more</span> : null}
          </span>
        </span>
      </button>
      <div
        ref={membersRef}
        id={kids}
        role="group"
        aria-label={words.label}
        hidden={!open}
        // A fold, as "See more": a search hit inside reveals it.
        data-fold={open ? 'open' : 'folded'}
        data-notice-group-members=""
        data-testid="thread-notice-group-members"
      >
        {children}
      </div>
    </div>
  )
})
