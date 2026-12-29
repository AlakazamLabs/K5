// The invitation at the foot of the Home nav: "Your 2026 with …". An offer,
// not an announcement: Show me or No thanks, and until Show me nothing is
// counted (stores/look-back.ts). No thanks takes it away on every device of
// this person, and says for a moment how to find it again: the command palette
// (the search under the list) keeps a quiet way back. Once seen it stays
// as one small line until the daemon stops offering it.
//
// It never makes Home jump: it waits until the agents are there, folds open
// (at once under reduced motion), and takes its room from the list alone, so
// the search and + under it stay where they are. In a low window, and beside an
// open "Get started", it is its title, one short line and the two buttons; with
// both, it waits.

import { useEffect, useLayoutEffect, useRef } from 'react'
import { Button } from '@/components/ui'
import { useReducedMotion } from '@/hooks/useReducedMotion'
import { PRODUCT_NAME } from '@/lib/brand'
import { LOOK_BACK_PROMISE } from '@/lib/look-back/words'
import { slowMotionTiming } from '@/lib/motion-timing'
import { useSetupChecklistShowing } from '@/stores/first-run'
import { LOOK_BACK_YEAR, useLookBackStore } from '@/stores/look-back'
import { useProjectsStore } from '@/stores/projects'

export const LOOK_BACK_TITLE = `Your ${LOOK_BACK_YEAR} with ${PRODUCT_NAME}`

// Whole class names: the stylesheet is made from what stands here.
const GONE_WHEN_LOW = '[@media(max-height:640px)]:hidden'
const ONLY_WHEN_LOW = 'hidden [@media(max-height:640px)]:block'

export function LookBackCard(): React.JSX.Element | null {
  const offer = useLookBackStore((s) => s.offer)
  const homeIsThere = useProjectsStore((s) => s.projects.length > 0)
  const settingUp = useSetupChecklistShowing()
  const justDeclined = useLookBackStore((s) => s.justDeclined)
  if (!offer?.show || !homeIsThere || (offer.choice === 'declined' && !justDeclined)) return null
  return <FoldOpen className={settingUp ? GONE_WHEN_LOW : ''}>{offer.choice === 'seen' ? <Seen /> : offer.choice === 'declined' ? <Declined /> : <Offer short={settingUp} />}</FoldOpen>
}

/** Opens from nothing to its own height when it first shows. */
function FoldOpen({ className, children }: { className: string; children: React.ReactNode }): React.JSX.Element {
  const ref = useRef<HTMLDivElement>(null)
  const still = useRef(useReducedMotion())
  useLayoutEffect(() => {
    const el = ref.current
    if (!el || still.current || typeof el.animate !== 'function') return
    const run = el.animate([{ height: '0px', opacity: 0 }, { height: `${el.offsetHeight}px`, opacity: 1 }], slowMotionTiming())
    return () => run.cancel()
  }, [])
  return (
    <div ref={ref} className={`no-drag flex-shrink-0 overflow-hidden ${className}`} aria-live="polite" data-look-back-fold="">
      {children}
    </div>
  )
}

/** How long the line after No thanks stays. */
export const DECLINED_LINE_MS = 8000

/** Where to find it again, for a moment; then it folds away. */
function Declined(): React.JSX.Element {
  const ref = useRef<HTMLParagraphElement>(null)
  const still = useReducedMotion()
  const forget = useLookBackStore((s) => s.forgetDeclined)
  useEffect(() => {
    let run: Animation | null = null
    const timer = window.setTimeout(() => {
      const el = ref.current
      if (!el || still || typeof el.animate !== 'function') return forget()
      run = el.animate([{ height: `${el.offsetHeight}px`, opacity: 1 }, { height: '0px', opacity: 0, paddingTop: '0px' }], slowMotionTiming())
      run.onfinish = forget
    }, DECLINED_LINE_MS)
    return () => {
      window.clearTimeout(timer)
      if (run) run.onfinish = null
    }
  }, [still, forget])
  return (
    <p ref={ref} className="overflow-hidden px-3 pt-2 type-hint text-[var(--color-text-secondary)]" data-look-back-note="">
      You’ll find it by searching for {LOOK_BACK_YEAR}.
    </p>
  )
}

function Seen(): React.JSX.Element {
  const showMe = useLookBackStore((s) => s.showMe)
  return (
    <div className="flex items-center gap-2 px-3 pt-2" data-look-back-card="seen">
      <span className="min-w-0 flex-1 truncate type-hint text-[var(--color-text-secondary)]">Your {LOOK_BACK_YEAR}</span>
      <Button variant="quiet" size="sm" onClick={showMe}>
        See it again
      </Button>
    </div>
  )
}

function Offer({ short }: { short: boolean }): React.JSX.Element {
  const error = useLookBackStore((s) => s.error)
  const showMe = useLookBackStore((s) => s.showMe)
  const decline = useLookBackStore((s) => s.decline)
  return (
    <section className="mx-3 mt-2 flex flex-col gap-1 rounded-box border border-[var(--color-border)] bg-[var(--color-bg)] p-3" aria-label={LOOK_BACK_TITLE} data-look-back-card="offer">
      <h2 className="type-name text-[var(--color-text-primary)]">{LOOK_BACK_TITLE}</h2>
      {!short && (
        <>
          <p className={`type-row text-[var(--color-text-primary)] ${GONE_WHEN_LOW}`}>Want to take a look?</p>
          <p className={`type-hint text-[var(--color-text-secondary)] ${GONE_WHEN_LOW}`}>{LOOK_BACK_PROMISE}</p>
        </>
      )}
      <p className={`type-hint text-[var(--color-text-secondary)] ${short ? '' : ONLY_WHEN_LOW}`}>Only you see it.</p>
      {error && (
        <p className="type-hint text-[var(--color-status-warn-text)]" role="status">
          That couldn’t be saved: {error}
        </p>
      )}
      <div className="mt-1 flex flex-wrap gap-2">
        <Button variant="accent" size="sm" onClick={showMe}>
          Show me
        </Button>
        <Button variant="quiet" size="sm" onClick={() => void decline()}>
          No thanks
        </Button>
      </div>
    </section>
  )
}
