// Where the floating Sessions pane goes (SessionsDock): pane or icon from the
// free margin beside the Thread's message column, and the pane's top and
// height cap from the chat area (sessionsPanePlace), measured from the Chat
// tab's shown body (useDockMeasure).
//
// The chat area runs from the header's button row to the column's foot, in
// every Thread: nothing in it that changes from one session to the next (the
// message box centred in an empty Thread, docked at the foot in one with
// messages, taller with a long draft) moves the pane. Swapping sessions in
// the Chat tab never moves it, not even for the frame in which a newly shown
// empty Thread centres its box.

import { useLayoutEffect, useRef, useState, type RefObject } from 'react'
import { useDockMeasure, type DockMeasure } from './useDockMeasure'
import { PANE_GAP, sessionsDockLayout, sessionsPanePlace, type DockMode } from '@/lib/sessions-dock-layout'

export interface SessionsPanePlace {
  m: DockMeasure | null
  mode: DockMode
  width: number
  top: number
  maxHeight: number | undefined
}

export function useSessionsPanePlace(
  hostRef: RefObject<HTMLElement | null>,
  paneRef: RefObject<HTMLElement | null>,
  bodyTabId: string | null,
  minimized: boolean,
): SessionsPanePlace {
  const m = useDockMeasure(hostRef, bodyTabId, true)
  const prevMode = useRef<DockMode | null>(null)
  const layout = sessionsDockLayout({ margin: m?.margin ?? 0, minimized, prev: prevMode.current })
  // Before the first measure, nothing floats.
  const mode: DockMode = m ? layout.mode : 'icon'
  prevMode.current = m ? mode : prevMode.current
  const paneHeight = usePaneHeight(paneRef, mode === 'pane')
  const headerBottom = m?.headerBottom ?? 44
  const floor = m ? m.height : 0
  // Until its first measure the pane counts as too tall (the top gap); the
  // measure lands before the first paint.
  const place = m ? sessionsPanePlace({ headerBottom, floor, paneHeight: paneHeight ?? Number.MAX_SAFE_INTEGER }) : null
  return { m, mode, width: layout.width, top: place?.top ?? headerBottom + PANE_GAP, maxHeight: place?.maxHeight }
}

/** The pane's own height (its rows, up to its cap), read before the first
 *  paint and again whenever it changes (a row comes or goes, the cap
 *  moves); null while the pane isn't drawn. */
function usePaneHeight(ref: RefObject<HTMLElement | null>, shown: boolean): number | null {
  const [h, setH] = useState<number | null>(null)
  useLayoutEffect(() => {
    const el = ref.current
    if (!shown || !el) {
      setH(null)
      return
    }
    const read = (): void => setH(el.offsetHeight)
    read()
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(read)
    ro?.observe(el)
    return () => ro?.disconnect()
  }, [ref, shown])
  return h
}
