// The Server view's pictures rail shows the pins, the focus group's agents and
// the active ones. An agent that is in none of them joins, under the last pin,
// while it needs you (as its picture's ring says it: a wait, or cards waiting
// on you), and leaves once answered. These are the rules of who is there
// (PicturesRail.tsx keeps the state, Sidebar.tsx draws them).
//
//   - Outside the pointer and the keyboard they are in the list's order, and an
//     answered one fades out (`leaving`) and then goes. If the pointer comes
//     back, or it needs you again, before it has gone, it stays.
//   - While the pointer is over the rail or the sidebar slid out of it, or the
//     keyboard is in it (`busy`), nothing changes: an answered one stays,
//     without its ring, and a new one waits, as it would push the list under
//     it down. So a press aimed at a picture lands on that agent.
//   - Hidden, the sidebar that slides in from the edge has them too
//     (EdgePeek.tsx): there everything is held from its first frame to its
//     last, so nothing changes while it is drawn.
//   - One that comes to the rail some other way (its group is picked, it
//     becomes active) goes the same way, once the pointer has left. One that
//     is pinned, retired or removed is out at once.

import { useCallback, useEffect, useLayoutEffect, useMemo, useState } from 'react'
import { useProjectsStore } from '@/stores/projects'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { useActiveBarFold, useActiveBarItems } from '@/components/Sidebar/ActiveBar'
import { tileZones } from '@/lib/desktop-mode/sidebar-tiles'
import { fastMotionTiming } from '@/lib/motion-timing'
import { useIdsNeedingYou } from './edge-peek-needs-you'

export interface Joined {
  /** The agents there, top to bottom. */
  ids: readonly string[]
  /** Those fading out. */
  leaving: readonly string[]
}

/** With whether any of them needs you still: held by the pointer or the
 *  keyboard, all of them may have been answered. */
export interface JoinedNow extends Joined {
  asking: boolean
}

export const NOBODY_JOINED: Joined = { ids: [], leaving: [] }

const same = (a: readonly string[], b: readonly string[]): boolean => a.length === b.length && a.every((v, i) => v === b[i])

/** Who is there now. `may`: every agent that isn't pinned, in the list's
 *  order; `needs`: those that need you and are nowhere in the rail. */
export function nextJoined(was: Joined, now: { may: readonly string[]; needs: ReadonlySet<string>; busy: boolean }): Joined {
  const there = was.ids.filter((id) => now.may.includes(id))
  const next: Joined = now.busy
    ? { ids: there, leaving: [] }
    : { ids: now.may.filter((id) => now.needs.has(id) || there.includes(id)), leaving: now.may.filter((id) => there.includes(id) && !now.needs.has(id)) }
  return same(next.ids, was.ids) && same(next.leaving, was.leaving) ? was : next
}

/** The fade is over: the ones that were leaving are gone. */
export function withoutLeaving(was: Joined): Joined {
  return was.leaving.length === 0 ? was : { ids: was.ids.filter((id) => !was.leaving.includes(id)), leaving: [] }
}

const NO_AGENTS: readonly { id: string; path: string }[] = []

/** The agents that aren't pinned, and those of them the rail shows. */
function usePlaces(on: boolean): { rest: readonly { id: string; path: string }[]; shown: ReadonlySet<string> } {
  const projects = useProjectsStore((s) => s.projects)
  const grouped = useFocusGroupsStore((s) => s.focusGroupsEnabled)
  const group = useFocusGroupsStore((s) => s.activeFocusGroupId)
  const active = useActiveBarItems()
  const folded = useActiveBarFold((s) => s.folded)
  return useMemo(() => {
    if (!on) return { rest: NO_AGENTS, shown: new Set<string>() }
    const listed = tileZones(projects, grouped ? group : null).rest
    return { rest: tileZones(projects, null).rest, shown: new Set([...listed, ...(folded ? [] : active)].map((p) => p.id)) }
  }, [on, projects, grouped, group, active, folded])
}

/** React: who has joined. `on`: the Server view, collapsed. `still`: with reduced
 *  motion nothing fades, an answered one just goes. */
export function useJoinedAgents(o: { on: boolean; busy: boolean; still: boolean }): JoinedNow {
  const { rest, shown } = usePlaces(o.on)
  // One string, so a change elsewhere on the server redraws nothing.
  const needing = useIdsNeedingYou(rest)
  const now = useMemo(
    () => ({ may: rest.map((p) => p.id), needs: new Set(needing.split('\n').filter((id) => id && !shown.has(id))), busy: o.busy }),
    [rest, shown, needing, o.busy],
  )
  const [joined, setJoined] = useState<Joined>(() => nextJoined(NOBODY_JOINED, { ...now, busy: false }))
  // Before the next paint: a pointer that has just come in finds them held.
  useLayoutEffect(() => setJoined((was) => nextJoined(was, now)), [now])
  const gone = useCallback(() => setJoined(withoutLeaving), [])
  const { leaving } = joined
  useEffect(() => {
    if (leaving.length === 0) return
    if (o.still) return gone()
    const t = setTimeout(gone, fastMotionTiming().duration)
    return () => clearTimeout(t)
  }, [leaving, o.still, gone])
  const { ids } = joined
  const asking = useMemo(() => {
    const now = new Set(needing.split('\n'))
    return ids.some((id) => now.has(id))
  }, [ids, needing])
  return useMemo(() => ({ ...joined, asking }), [joined, asking])
}
