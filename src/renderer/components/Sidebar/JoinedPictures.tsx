// The pictures rail's agents that are nowhere else in it and need you now
// (Layout/joined-agents.ts says who), under a "Needs you" caption: slim, their
// pictures under the last pin; slid out, whole rows at the same place, or
// under the tiles (DesktopMode/DesktopSidebarTiles.tsx; `except`: those that
// have a tile there). Hidden, the sidebar slid in from the edge has the same
// block (EdgePeek.tsx). Slim, a short rule stands where the caption is. The
// words go once everybody in it is answered; the room stays. They keep
// to the list's visible part however far it is scrolled, and with more of them
// than fit they scroll by themselves (Layout/pictures-rail.css). Each fades in
// as it joins and out as it leaves; what is under it closes up.

import { useId, useLayoutEffect, useRef } from 'react'
import type { useProjectsStore } from '@/stores/projects'
import { useJoined } from '@/components/Layout/pictures-rail-context'
import { RailRule } from '@/components/Layout/RailRule'
import { useReducedMotion } from '@/hooks/useReducedMotion'
import { ROW_CAPTION_CLASS } from '@/components/Home/groups/HomeRowCaption'
import { useRowFlip } from '@/components/Home/groups/useRowFlip'
import { fastMotionTiming } from '@/lib/motion-timing'
import { NavRowDivider, SingleProjectItem } from './Sidebar'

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
  const key = ids.join('\n')
  useLayoutEffect(() => {
    const el = box.current
    if (!el) return
    const h = el.offsetHeight
    const by = (was.current ?? h) - h
    was.current = h
    if (by === 0 || reduced || typeof el.animate !== 'function') return
    for (let n = el.nextElementSibling; n; n = n.nextElementSibling) n.animate([{ transform: `translateY(${by}px)` }, { transform: 'none' }], fastMotionTiming())
  }, [key, reduced])
  const going = ids.length > 0 && ids.every((id) => joined?.leaving.includes(id))
  return (
    <div
      ref={box}
      data-rail-joined={ids.length > 0 ? '' : undefined}
      data-leaving={going ? '' : undefined}
      role={ids.length > 0 && asking ? 'group' : undefined}
      aria-labelledby={ids.length > 0 && asking ? captionId : undefined}
    >
      {ids.length > 0 && (
        <>
          <RailRule place="joined" />
          <div id={captionId} className={ROW_CAPTION_CLASS} data-rail-joined-caption="" data-answered={asking ? undefined : ''} aria-hidden={asking ? undefined : true}>
            Needs you
          </div>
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
