// Kept open the Server view's sidebar has them too (KeptOpenNeedsYou.tsx), and
// who has joined is handed on as one form of the sidebar takes another's place.
//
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
//   - The one that is open (selected) stays, answered or not, by you, by
//     somebody else or on another device, for as long as it is the open one:
//     nobody is left standing where the row was. It goes once another agent is
//     open. Being open alone brings nobody in. With nobody asking any more and
//     the sidebar left alone the caption's line closes (`quiet`).
//   - All of this is one login's. When it ends, or another server is shown,
//     nobody is kept: not one that lingers, is held or is open, nor what one
//     form hands to the next. The next login starts from its own answers.
//   - One that comes to the rail some other way (its group is picked, it
//     becomes active) goes the same way, once the pointer has left. One that
//     is pinned, retired or removed is out at once.

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { connectedLogin } from '@/lib/connected-login'
import { useConnectHostStore } from '@/stores/connect-host'
import { useProjectsStore } from '@/stores/projects'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { useRoomCovered } from '@/lib/room-covered'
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
 *  keyboard, or open, all of them may have been answered. `quiet`: that, and
 *  the caption's room is closed, until somebody asks again. */
export interface JoinedNow extends Joined {
  asking: boolean
  quiet: boolean
}

export const NOBODY_JOINED: Joined = { ids: [], leaving: [] }

const same = (a: readonly string[], b: readonly string[]): boolean => a.length === b.length && a.every((v, i) => v === b[i])

/** Who is there now. `may`: every agent that isn't pinned, in the list's
 *  order; `needs`: those that need you and are nowhere in the rail; `open`:
 *  the open agent, which stays if it is there. */
export function nextJoined(was: Joined, now: { may: readonly string[]; needs: ReadonlySet<string>; busy: boolean; open?: string | null }): Joined {
  const there = was.ids.filter((id) => now.may.includes(id))
  const next: Joined = now.busy
    ? { ids: there, leaving: [] }
    : { ids: now.may.filter((id) => now.needs.has(id) || there.includes(id)), leaving: now.may.filter((id) => there.includes(id) && !now.needs.has(id) && id !== now.open) }
  return same(next.ids, was.ids) && same(next.leaving, was.leaving) ? was : next
}

/** The fade is over: the ones that were leaving are gone. */
export function withoutLeaving(was: Joined): Joined {
  return was.leaving.length === 0 ? was : { ids: was.ids.filter((id) => !was.leaving.includes(id)), leaving: [] }
}

const NO_AGENTS: readonly { id: string; path: string }[] = []

/** The agents that aren't pinned, and those of them the rail shows. */
function usePlaces(on: boolean): { rest: readonly { id: string; path: string }[]; shown: ReadonlySet<string>; listed: ReadonlySet<string> } {
  const projects = useProjectsStore((s) => s.projects)
  const grouped = useFocusGroupsStore((s) => s.focusGroupsEnabled)
  const group = useFocusGroupsStore((s) => s.activeFocusGroupId)
  const active = useActiveBarItems()
  const folded = useActiveBarFold((s) => s.folded)
  return useMemo(() => {
    if (!on) return { rest: NO_AGENTS, shown: new Set<string>(), listed: new Set<string>() }
    const listed = tileZones(projects, grouped ? group : null).rest
    return { rest: tileZones(projects, null).rest, shown: new Set([...listed, ...(folded ? [] : active)].map((p) => p.id)), listed: new Set(listed.map((p) => p.id)) }
  }, [on, projects, grouped, group, active, folded])
}

/** Who has joined in the form of the sidebar that is drawn now: the one that
 *  takes its place (kept open, slid out) starts with them, for the same login. */
let handed: { owner: object; login: string | null; joined: Joined; quiet: boolean } | null = null

/** `needing` (ids, one a line) with those that stopped needing you less than
 *  `ms` ago: a state that flips back and forth never makes one come and go.
 *  Only within one login. */
function useLingering(needing: string, ms: number, login: string | null): string {
  const [kept, setKept] = useState<{ login: string | null; ids: readonly string[] }>({ login, ids: NOBODY_JOINED.ids })
  const late = kept.login === login ? kept.ids : NOBODY_JOINED.ids
  const was = useRef({ login, needing })
  useLayoutEffect(() => {
    const now = needing.split('\n').filter(Boolean)
    const dropped = ms > 0 && was.current.login === login ? was.current.needing.split('\n').filter((id) => id && !now.includes(id)) : []
    was.current = { login, needing }
    setKept((k) => {
      const ids = k.login === login ? k.ids : NOBODY_JOINED.ids
      const next = [...new Set([...ids, ...dropped])].filter((id) => !now.includes(id))
      return k.login === login && same(next, k.ids) ? k : { login, ids: next }
    })
  }, [needing, ms, login])
  useEffect(() => {
    if (late.length === 0) return
    const t = setTimeout(() => setKept({ login, ids: NOBODY_JOINED.ids }), ms)
    return () => clearTimeout(t)
  }, [late, ms, login])
  return useMemo(() => (late.length === 0 ? needing : [...needing.split('\n').filter(Boolean), ...late].join('\n')), [needing, late])
}

/** React: who has joined. `on`: the Server view. `still`: with reduced
 *  motion nothing fades, an answered one just goes. `linger` (ms): how long an
 *  answered one stays at least, nobody using the sidebar. */
export function useJoinedAgents(o: { on: boolean; busy: boolean; still: boolean; linger?: number }): JoinedNow {
  const { rest, shown, listed } = usePlaces(o.on)
  // In the group that is shown it has its own place, and goes there.
  // A Grok Bot or a Home chat over its room is another one open.
  const active = useProjectsStore((s) => s.activeProjectId)
  const selected = useRoomCovered() ? null : active
  const open = selected !== null && !listed.has(selected) ? selected : null
  // One string, so a change elsewhere on the server redraws nothing.
  const login = useConnectHostStore(connectedLogin)
  const needing = useLingering(useIdsNeedingYou(rest), o.linger ?? 0, login)
  const now = useMemo(
    () => ({ may: rest.map((p) => p.id), needs: new Set(needing.split('\n').filter((id) => id && !shown.has(id))), busy: o.busy, open }),
    [rest, shown, needing, o.busy, open],
  )
  const before = o.on && handed?.login === login ? handed : null
  const [joined, setJoined] = useState<Joined>(() => before?.joined ?? nextJoined(NOBODY_JOINED, { ...now, busy: false }))
  // Before the next paint: a pointer that has just come in finds them held.
  useLayoutEffect(() => setJoined((was) => nextJoined(was, now)), [now])
  const [owner] = useState(() => ({}))
  const { on } = o
  const [quiet, setQuiet] = useState(() => !!before?.quiet)
  // Another login, or none: from nothing, in this very render.
  const [whose, setWhose] = useState(login)
  if (whose !== login) {
    setWhose(login)
    setJoined(nextJoined(NOBODY_JOINED, { ...now, busy: false }))
    setQuiet(false)
  }
  useLayoutEffect(() => {
    if (on) handed = { owner, login, joined, quiet }
  }, [on, owner, login, joined, quiet])
  useLayoutEffect(
    () => () => {
      if (handed?.owner === owner) handed = null
    },
    [owner],
  )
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
  // Its line closes over the open one when nobody uses the sidebar, and opens
  // when one asks.
  // It stays closed while the last one fades out.
  const held = !asking && ids.length > 0
  const staying = held && open !== null && ids.includes(open)
  useLayoutEffect(() => {
    if (!held) setQuiet(false)
    else if (!o.busy && staying) setQuiet(true)
  }, [held, staying, o.busy])
  return useMemo(() => ({ ...joined, asking, quiet: quiet && held }), [joined, asking, quiet, held])
}
