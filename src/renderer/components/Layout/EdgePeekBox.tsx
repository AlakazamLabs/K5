// The hidden sidebar's open box (EdgePeek.tsx): today's open sidebar in a
// nav tile, sliding in over the page inside a box of its final size (the box
// is what is claimed over Browser pages, from its first frame).
//
//   - The pointer over it, or a drag and drop over it, keeps it open; a
//     pointer (not a finger) leaving it starts the close.
//   - Focus anywhere in it keeps it open (Tab through it with the pointer
//     elsewhere).
//   - A click on an agent switches, and it stays until the pointer leaves it
//     (edge-peek.ts, `picked`). In Home a row or tile that opens says so
//     itself (lib/home-pick): one that can't open is no pick.
//   - Its resize edge is drawn inside it (no gap layer here), so a press on
//     the edge is a press in it.
//   - Closing, it is inert and takes no pointer: nothing invisible blocks.

import { useEffect, useRef, type ReactNode, type RefObject } from 'react'
import { NavTile } from './NavTile'
import { GapEdgeLayer } from './GapEdge'
import { HOLD_FOCUS, type EdgePeekController } from './edge-peek'

/** A click on one of these in the panel switches agent: a pick. */
const AGENT_PICK = '[data-project-id], [data-agent-row], [data-active-row]'
/** Home's rows and tiles say so themselves when they open (lib/home-pick). */
const HOME_PICK = '[data-home-row], [data-home-tile]'

export function PeekBox({
  boxRef,
  panelRef,
  ctl,
  mouse,
  width,
  shown,
  closing,
  onSettled,
  children,
}: {
  boxRef: RefObject<HTMLDivElement | null>
  panelRef: RefObject<HTMLDivElement | null>
  ctl: EdgePeekController
  /** The last press was a mouse's. */
  mouse: RefObject<boolean>
  width: number
  shown: boolean
  closing: boolean
  onSettled: (shown: boolean) => void
  children: ReactNode
}): React.JSX.Element {
  // A drag over it (a file, an agent) counts as the pointer over it.
  const drags = useRef(0)
  useEffect(() => {
    const end = (): void => {
      if (drags.current === 0) return
      drags.current = 0
      ctl.panelLeave()
    }
    window.addEventListener('drop', end, true)
    window.addEventListener('dragend', end, true)
    return () => {
      window.removeEventListener('drop', end, true)
      window.removeEventListener('dragend', end, true)
    }
  }, [ctl])
  return (
    <div
      ref={boxRef}
      data-edge-peek-box=""
      data-closing={closing ? '' : undefined}
      inert={closing}
      style={{ width }}
      onPointerEnter={(e) => {
        if (e.pointerType !== 'touch') ctl.panelEnter()
      }}
      onPointerLeave={(e) => {
        if (e.pointerType !== 'touch') ctl.panelLeave()
      }}
      onDragEnter={() => {
        if (drags.current++ === 0) ctl.panelEnter()
      }}
      onDragLeave={() => {
        if (drags.current > 0 && --drags.current === 0) ctl.panelLeave()
      }}
      onFocus={() => ctl.hold(HOLD_FOCUS, true)}
      onBlur={(e) => ctl.hold(HOLD_FOCUS, !!e.relatedTarget && !!boxRef.current?.contains(e.relatedTarget as Node))}
      onClick={(e) => {
        const t = e.target as Element
        if (!t.closest?.(HOME_PICK) && t.closest?.(AGENT_PICK)) ctl.picked(mouse.current)
      }}
    >
      <div
        ref={panelRef}
        data-edge-peek-panel=""
        data-shown={shown ? '' : undefined}
        onTransitionEnd={(e) => {
          if (e.target === e.currentTarget) onSettled(shown)
        }}
      >
        <NavTile className="h-full" style={{ width }}>
          <GapEdgeLayer value={null}>{children}</GapEdgeLayer>
        </NavTile>
      </div>
    </div>
  )
}
