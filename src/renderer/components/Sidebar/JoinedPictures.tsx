// The pictures rail's agents that are nowhere else in it and need you now
// (Layout/joined-agents.ts says who), under a "Needs you" caption: slim, their
// pictures under the last pin; slid out, whole rows at the same place, or
// under the tiles (DesktopMode/DesktopSidebarTiles.tsx; `except`: those that
// have a tile there). The sidebar slid in from the edge (EdgePeek.tsx) and the
// one kept open (Layout/KeptOpenNeedsYou.tsx) have the same block. Slim, a short rule stands where the caption is. The
// words go once everybody in it is answered; the room stays while the sidebar
// is in use, then closes over the open agent's row (`quiet`). They keep
// to the list's visible part however far it is scrolled, and with more of them
// than fit they scroll by themselves (Layout/pictures-rail.css). Each fades in
// as it joins and out as it leaves; what is under it closes up.

import { useId, useLayoutEffect, useRef, type RefObject } from 'react'
import type { useProjectsStore } from '@/stores/projects'
import { useJoined } from '@/components/Layout/pictures-rail-context'
import { RailRule } from '@/components/Layout/RailRule'
import { useReducedMotion } from '@/hooks/useReducedMotion'
import { ROW_CAPTION_CLASS } from '@/components/Home/groups/HomeRowCaption'
import { useRowFlip } from '@/components/Home/groups/useRowFlip'
import { boxScale } from '@/lib/app-zoom'
import { fastMotionTiming } from '@/lib/motion-timing'
import { NavRowDivider, SingleProjectItem } from './Sidebar'

/** The fade over a row that runs on under the block, at most this high (px). */
const FADE_PX = 20

/** Held at an edge of the list, the block lies over rows: how far they run on
 *  under it, past either end, up to the fade's height (pictures-rail.css draws it). It grows
 *  with the scrolling, and there is none where nothing lies beneath. */
function useFades(box: RefObject<HTMLDivElement | null>, key: string): void {
  useLayoutEffect(() => {
    const el = box.current
    const scroller = el?.closest<HTMLElement>('[data-scroll-edges-list]')
    if (!el || !scroller) return
    let raf = 0
    const read = (): void => {
      raf = 0
      const scale = boxScale()
      const b = el.getBoundingClientRect()
      const [over, under] = [el.previousElementSibling, el.nextElementSibling].map((n) => n?.getBoundingClientRect())
      const px = (by: number): string => `${b.height > 0 ? Math.round(Math.max(0, Math.min(FADE_PX, by / scale)) * 10) / 10 : 0}px`
      el.style.setProperty('--joined-fade-over', px(Math.max(over && over.height > 0 ? over.bottom - b.top : 0, under ? b.top - under.top : 0)))
      el.style.setProperty('--joined-fade-under', px(Math.max(under ? b.bottom - under.top : 0, over && over.height > 0 ? over.bottom - b.bottom : 0)))
    }
    const soon = (): void => {
      if (raf === 0) raf = requestAnimationFrame(read)
    }
    read()
    scroller.addEventListener('scroll', soon, { passive: true })
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(soon)
    for (const n of [scroller, el, el.previousElementSibling, el.nextElementSibling]) if (n) ro?.observe(n)
    return () => {
      scroller.removeEventListener('scroll', soon)
      ro?.disconnect()
      if (raf !== 0) cancelAnimationFrame(raf)
    }
  }, [box, key])
}

const CLOSE_UP = 'transform var(--motion-duration-fast) var(--motion-ease-standard)'
const NOBODY: readonly string[] = []

export function JoinedPictures({
  projects,
  activeProjectId,
  onContextMenu,
  except = NOBODY,
}: {
  projects: ReturnType<typeof useProjectsStore.getState>['projects']
  activeProjectId: string | null
  onContextMenu: (e: React.MouseEvent, projectId: string) => void
  except?: readonly string[]
}): React.JSX.Element {
  const joined = useJoined()
  const reduced = useReducedMotion()
  const box = useRef<HTMLDivElement>(null)
  const rows = useRef<HTMLDivElement>(null)
  const all = joined?.ids ?? NOBODY
  const ids = except.length > 0 ? all.filter((id) => !except.includes(id)) : all
  const captionId = useId()
  const asking = !!joined?.asking
  useRowFlip(rows, ids, !reduced, 'joined', '[data-rail-joined-agent]', 'data-rail-joined-agent', CLOSE_UP)
  // What is under them glides to its new place.
  const was = useRef<number | null>(null)
  const quiet = !!joined?.quiet
  const key = `${quiet} ${ids.join('\n')}`
  useFades(box, key)
  const wasQuiet = useRef(quiet)
  useLayoutEffect(() => {
    const el = box.current
    if (!el) return
    // With the heading that ends it (Sidebar.tsx): it comes and goes with it.
    const end = el.nextElementSibling
    const h = el.offsetHeight + (end instanceof HTMLElement && end.matches('[data-joined-end]') ? end.offsetHeight : 0)
    const by = (was.current ?? h) - h
    was.current = h
    const closed = wasQuiet.current !== quiet
    wasQuiet.current = quiet
    if (by === 0 || reduced || typeof el.animate !== 'function') return
    // In the list's own scroller: all that follows. In the column: the group
    // picker and the list's rows, inside its scroller; Active and the foot
    // below stay where they are.
    const inList = !!el.closest('[data-agents-nav-list]')
    // The caption's line closed or opened: its rows move too.
    const under: Element[] = closed && rows.current ? [rows.current] : []
    for (let n = el.nextElementSibling; n; n = n.nextElementSibling) {
      if (inList || n.matches('[data-nav-picker-row]')) under.push(n)
      else if (n.matches('[data-agents-nav-list]')) under.push(...Array.from(n.children))
    }
    for (const n of under) n.animate([{ transform: `translateY(${by}px)` }, { transform: 'none' }], fastMotionTiming())
  }, [key, quiet, reduced])
  const going = ids.length > 0 && ids.every((id) => joined?.leaving.includes(id))
  return (
    <div
      ref={box}
      data-rail-joined={ids.length > 0 ? '' : undefined}
      data-leaving={going ? '' : undefined}
      data-quiet={quiet ? '' : undefined}
      role={ids.length > 0 && asking ? 'group' : undefined}
      aria-labelledby={ids.length > 0 && asking ? captionId : undefined}
    >
      {ids.length > 0 && (
        <>
          <RailRule place="joined" />
          {!quiet && (
            <div id={captionId} className={ROW_CAPTION_CLASS} data-rail-joined-caption="" data-answered={asking ? undefined : ''} aria-hidden={asking ? undefined : true}>
              Needs you
            </div>
          )}
          <div ref={rows} className="relative" data-rail-joined-rows="">
            {ids.map((id) => {
              const project = projects.find((p) => p.id === id)
              if (!project) return null
              return (
                <div key={id} data-project-id={id} data-nav-row="" data-rail-joined-agent={id} data-leaving={joined?.leaving.includes(id) ? '' : undefined}>
                  <SingleProjectItem project={project} isActive={id === activeProjectId} onContextMenu={onContextMenu} />
                </div>
              )
            })}
          </div>
          <NavRowDivider />
        </>
      )}
    </div>
  )
}
