// The top bar's "Needs you": the warning triangle and the number of agents
// whose terminal waits for this person (useStalledAgents), after the page
// buttons and before the people, with the bar's divider before it. Nobody
// waiting: nothing at all, divider included. Home, the Server view, every
// page and Desktop mode's bottom bar draw it (they all draw NavLeft).
//
//   - With people there it stands first in their piece of the bar, before a
//     divider of its own, so Terminal's joined frame holds buttons, triangle
//     and people as one; with nobody there it is that piece alone. In Home
//     the page buttons have no frame, and it gets none either.
//   - It comes in by growing from nothing, so the people glide aside and the
//     page buttons stay put (none with Reduce Motion). A page that mounts with
//     agents already waiting shows it at once.
//   - Its name and tip say how many and who; the number is the list's length,
//     less the questions this login was found unable to open (nobody here
//     can clear those).
//   - Only where the window is mounted (not in a Focus, Ticket or Call window).

import { useEffect, useMemo, useRef } from 'react'
import { StatusGlyph } from '@/components/AgentStatus/StatusGlyphs'
import TopBarPipe from '@/components/TopBar/TopBarPipe'
import { navNeckStyle } from '@/components/TopBar/top-bar-merge'
import { usePresenceStore, shouldShowRoster } from '@/stores/presence'
import { useStalledAgents } from '@/lib/needs-you/stalled-agents'
import { useTip } from '@/lib/tip'
import { triangleLabel } from './needs-you-rows'
import { notOpenedKey, openNeedsYou, useNeedsYouWindowStore } from './needs-you-window-store'
import { useConnectHostStore } from '@/stores/connect-host'
import { connectedLogin } from '@/lib/connected-login'
import './needs-you.css'

/** The triangle's box, px: its ink stands as high as the page icons beside it. */
export const NEEDS_YOU_TRIANGLE_PX = 24
/** The number's size, px, to match. */
export const NEEDS_YOU_NUMBER_PX = 13
/** The triangle's empty edge is pulled in so the gaps stay those of the
 *  rows' 18px triangle (3.5 of 24 units empty each side). */
const PULL = (18 * 3.5) / 24 - (NEEDS_YOU_TRIANGLE_PX * 3.5) / 24

function Triangle({ count, label }: { count: number; label: string }): React.JSX.Element {
  const tip = useTip()
  // A press on it while the window is open closes the window (a press
  // outside it); the click that follows doesn't open it again.
  const ref = useRef<HTMLButtonElement>(null)
  const pressedOpen = useRef(false)
  useEffect(() => {
    const onDown = (e: PointerEvent): void => {
      if (e.target instanceof Node && ref.current?.contains(e.target)) pressedOpen.current = useNeedsYouWindowStore.getState().open
    }
    window.addEventListener('pointerdown', onDown, true)
    return () => window.removeEventListener('pointerdown', onDown, true)
  }, [])
  return (
    <button
      type="button"
      data-ny-triangle=""
      aria-haspopup="dialog"
      aria-label={label}
      title={tip(label)}
      // A click from the keyboard (Enter, Space) has no pointer behind it.
      ref={ref}
      onClick={(e) => {
        const wasOpen = pressedOpen.current
        pressedOpen.current = false
        // A click with a modifier is meant for something else.
        if (e.metaKey || e.ctrlKey || e.altKey || e.shiftKey || (wasOpen && e.detail > 0)) return
        openNeedsYou(e.detail === 0 ? 'keyboard' : 'pointer')
      }}
      // The ring and the hover fill of the window's own controls (Open agent,
      // the ×): cut in Terminal, a pill in Glass.
      data-k2-chamfer="control"
      className="k2-focus flex h-6 flex-none items-center gap-1 rounded-[var(--radius-pill)] px-1.5 transition-colors [--k2-ch-bw:0px] hover:bg-[color-mix(in_srgb,var(--color-text-primary)_10%,transparent)] no-drag"
      style={{ WebkitAppRegion: 'no-drag' } as React.CSSProperties}
    >
      <span className="flex flex-none text-[var(--ny-edge)]" style={{ marginInline: PULL, marginBlock: -8 }}>
        <StatusGlyph status="needs-you" size={NEEDS_YOU_TRIANGLE_PX} />
      </span>
      <span data-ny-num="" className="font-medium tabular-nums leading-none text-[var(--color-text-primary)]" style={{ fontSize: NEEDS_YOU_NUMBER_PX }}>
        {count}
      </span>
    </button>
  )
}

/** Did the list go from nobody to somebody while this bar was on screen? */
function useEnter(count: number): boolean {
  const prev = useRef<number | null>(null)
  const enter = prev.current === 0 && count > 0
  useEffect(() => {
    prev.current = count
  }, [count])
  return enter
}

/** NavLeft's slot before the people. `inPeople`: the part inside the
 *  people's own piece (NavPeopleBubble's `lead`). */
export function NeedsYouInBar({ home, inPeople = false }: { home: boolean; inPeople?: boolean }): React.JSX.Element | null {
  const all = useStalledAgents()
  const login = useConnectHostStore((s) => {
    const l = connectedLogin(s)
    return l ? `${l}\n${s.sessionEpoch}` : null
  })
  const notOpened = useNeedsYouWindowStore((s) => s.notOpened)
  const hosted = useNeedsYouWindowStore((s) => s.hosts > 0)
  const agents = useMemo(
    () => (notOpened.size === 0 || !login ? all : all.filter((a) => !notOpened.has(notOpenedKey(login, a.key, a.since)))),
    [all, notOpened, login],
  )
  const people = usePresenceStore((s) => shouldShowRoster(s.roster, s.supported))
  const enter = useEnter(agents.length)
  if (agents.length === 0 || !hosted) return null
  const triangle = <Triangle count={agents.length} label={triangleLabel(agents)} />
  if (inPeople) {
    return (
      <span className="flex flex-none items-center self-stretch" data-ny-bar="" data-ny-enter={enter ? '' : undefined}>
        {triangle}
        <span aria-hidden="true" data-ny-inner-pipe="" />
      </span>
    )
  }
  // The people's piece holds it (NavPeopleBubble draws it there).
  if (!home && people) return null
  return (
    <>
      <TopBarPipe style={navNeckStyle(true)} />
      <div
        {...(home ? { 'data-ny-plain': '' } : { 'data-nav-people': '', 'data-material': 'frost', 'data-frost-shape': 'pill' })}
        data-ny-bar=""
        data-ny-enter={enter ? '' : undefined}
        className="flex flex-none items-center no-drag"
        style={navNeckStyle(true)}
      >
        {triangle}
      </div>
    </>
  )
}
