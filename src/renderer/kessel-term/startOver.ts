// A terminal pane starts over: picture, line and input. It asks anew after this (TerminalPane).

import type { MutableRefObject, RefObject } from 'react'
import type { EarlyGrid } from './earlyGrid'
import type { GridDial } from './gridDialRetry'
import type { InPlaceResync } from './gridResync'
import { dropComposing, type Composing } from './shadowInput'
import type { TermGridSnapshot } from './terminal-grid'

type Ref<T> = MutableRefObject<T>

/** The pane's own refs and setters, by their names there. */
export interface PaneParts {
  reconnectTimerRef: Ref<ReturnType<typeof setTimeout> | null>
  inPlaceResyncRef: Ref<InPlaceResync | null>
  gridDialRef: Ref<GridDial | null>
  replaceExistingRef: Ref<boolean>
  replaceDialPendingRef: Ref<boolean>
  wsRef: Ref<WebSocket | null>
  earlyGridRef: Ref<EarlyGrid | null>
  frameCoalescerRef: Ref<{ clear: () => void } | null>
  pendingInputRef: Ref<unknown>
  composingRef: Ref<Composing>
  shadowInputRef: RefObject<HTMLTextAreaElement | null>
  liveGridRef: Ref<TermGridSnapshot | null>
  snapshotRef: Ref<TermGridSnapshot | null>
  domSelectAllRef: Ref<boolean>
  containerRef: RefObject<HTMLElement | null>
  webglSelectionRef: Ref<unknown>
  setSelectionVersion: (next: (v: number) => number) => void
  commitScrollPx: (px: number) => unknown
  setSnapshot: (next: TermGridSnapshot | null) => void
}

export function startOver(p: PaneParts): void {
  if (p.reconnectTimerRef.current !== null) clearTimeout(p.reconnectTimerRef.current)
  p.reconnectTimerRef.current = null
  p.inPlaceResyncRef.current?.cancel()
  p.gridDialRef.current?.abort.abort()
  p.gridDialRef.current = null
  p.replaceExistingRef.current = false
  p.replaceDialPendingRef.current = false
  const ws = p.wsRef.current
  p.wsRef.current = null
  if (ws) {
    // This line is done.
    ws.onmessage = ws.onerror = ws.onclose = null
    ws.close(1000, 'next-login')
  }
  p.earlyGridRef.current?.drop()
  p.frameCoalescerRef.current?.clear()
  p.pendingInputRef.current = null
  dropComposing(p.composingRef.current)
  if (p.shadowInputRef.current) p.shadowInputRef.current.value = ''
  const was = p.liveGridRef.current
  const empty = was && { ...was, grid: was.grid.map(() => []), scrollback: [], cursor: { row: 0, col: 0, visible: false }, displayOffset: 0, altScreen: false }
  p.liveGridRef.current = empty
  p.snapshotRef.current = empty
  p.domSelectAllRef.current = false
  const sel = window.getSelection()
  if (sel?.anchorNode && p.containerRef.current?.contains(sel.anchorNode)) sel.removeAllRanges()
  p.webglSelectionRef.current = null
  p.setSelectionVersion((v) => v + 1)
  p.commitScrollPx(0)
  p.setSnapshot(empty)
}
