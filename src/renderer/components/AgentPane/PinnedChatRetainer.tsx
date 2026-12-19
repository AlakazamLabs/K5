// Pinned-chat background retention — the per-window retainer.
// Design: .k2/notes/pinned-chat-background-render-design.md §2.2/§2.3.
//
// The load-bearing fact: workspace switching FULLY UNMOUNTS the outgoing
// workspace's panes (`stashWorkspace` sets tabs: []), so "keep the
// grid-WS while hidden" alone cannot span workspaces — the component
// that owned the socket is gone. The retainer moves OWNERSHIP of the
// pinned-chat React instance out of the per-workspace tab tree into a
// per-window host that survives switches:
//
//   - `PinnedChatRetainer` (mounted once in App, all layout branches at
//     the same child position so branch switches never remount it) owns
//     one `AgentChatPane` instance per retained workspace.
//   - Each instance renders through `createPortal` into a STABLE
//     per-workspace container div. While the Agents page is drawn the
//     containers lie on top of each other on one layer (`PinnedChatStage`)
//     and a switch moves one out of sight and one in (pinnedChatPlace.ts);
//     a chat that can't be shown there is physically re-parented
//     (appendChild) between its tab's `PinnedChatSlot` and an
//     off-screen hidden host. The portal's container prop never changes
//     — React would REMOUNT the children if it did (reconcileSinglePortal
//     keys on containerInfo; the design note's "changing a portal's
//     container moves the DOM" is wrong for naive createPortal) — so
//     state, grid-WS, scroll offset and snapshot all survive; re-show is
//     literally the same DOM appearing in the slot.
//   - `PinnedChatGate` is what the pinned Chat tab renders (AgentPane
//     dispatches here): a slot when the workspace is exempt, or today's
//     inline `AgentChatPane` otherwise (legacy daemon / non-Active /
//     kill switch) — byte-identical fallback.
//
// Retained-set policy (owner decisions, pure module
// kessel-term/retainedChat.ts): MRU by visit, cap max(10, or 5 on a
// server elsewhere; pinned-to-top count), Active-membership required, host switch drops everything.
// seedBoot does not spawn — Active rows are display-only until a visit.

import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { AgentChatPane } from './AgentChatPane'
import { DesktopGlSlotContext, FrontWindowContext, TabVisibilityContext, useDesktopGlSlot, useIsFrontWindow, useIsTabVisible } from '@/contexts/TabVisibilityContext'
import { useActiveStore } from '@/stores/active'
import { useStore } from 'zustand'
import { useProjectsStore } from '@/stores/projects'
import { useRoom, useRoomProjects, useRoomSupports } from '@/components/Room/RoomContext'
import { useServerSupports } from '@/lib/server-capabilities'
import {
  useRetainedChatStore,
  type RetainedChatEntry,
  type RetainedChatSlotKind,
} from '@/stores/retained-chat'
import { BASE_RETAINED_CAP, BASE_RETAINED_CAP_REMOTE, computeRetainedSet } from '@/kessel-term/retainedChat'
import { readDebugKey } from '@/lib/debug-keys'
import { guardOffWindowChats } from '@/lib/off-window-chat'
import { PinnedChatPlaces } from './pinnedChatPlace'

/** Escape hatch: `localStorage.K5_PINNED_RETAIN_OFF = '1'` (or the older
 *  `K2SO_PINNED_RETAIN_OFF`) restores park-on-hidden everywhere without a
 *  rebuild (read per render — flip takes effect on the next workspace
 *  switch). */
export function retentionDisabled(): boolean {
  return readDebugKey('PINNED_RETAIN_OFF') === '1'
}

/** `localStorage.K5_CHAT_STAGE_OFF = '1'`: kept chats are moved between their
 *  tab and the hidden host on every switch, as before 0.47.7. Read when the
 *  Agents page is drawn. */
function stageDisabled(): boolean {
  return readDebugKey('CHAT_STAGE_OFF') === '1'
}

interface PinnedChatGateProps {
  agentName: string
  projectPath: string
  restoredSessionId?: string
}

/**
 * What the pinned Chat tab's pane item renders. Exemption predicate
 * (design §2.1): daemon-owned pinned chat (capability) ∧ workspace in
 * the canonical Active section ∧ retention not killed. Exempt → an
 * empty slot the retainer portals the retained instance into.
 * Not exempt → inline `AgentChatPane`, exactly today's path.
 */
/**
 * The workspace's project id when its pinned Chat is retained (the
 * exemption predicate above), else null. A Design tab uses the same answer:
 * it shows the Chat beside its page only through a retained slot, never a
 * second inline `AgentChatPane` (D-A7).
 */
export function useRetainedChatProjectId(projectPath: string): string | null {
  const room = useRoom()
  // MS3 — the room's own project list.
  const projectId = useRoomProjects(
    (projects) => projects.find((p) => p.path === projectPath)?.id ?? null,
  )
  const daemonOwnsChat = useRoomSupports('daemon-pinned-chat')
  // MS14: the room's server's Active set.
  const isActive = useStore(
    room.activeSet,
    (s) => projectId !== null && s.activeProjectIds.has(projectId),
  )
  // The retainer holds the PRIMARY room's chats only (MS14); a pinned
  // room's chat renders inline.
  const exempt =
    room.isPrimary && daemonOwnsChat && projectId !== null && isActive && !retentionDisabled()
  return exempt ? projectId : null
}

/** The inline pane's message box has the caret or words in it. */
function inlineComposeInUse(wrap: HTMLElement | null): boolean {
  if (!wrap) return false
  const active = typeof document !== 'undefined' ? document.activeElement : null
  if (active instanceof HTMLTextAreaElement && wrap.contains(active) && active.closest('[data-compose-bar]')) return true
  for (const ta of wrap.querySelectorAll<HTMLTextAreaElement>('[data-compose-bar] textarea')) {
    if (ta.value.length > 0) return true
  }
  return false
}

export function PinnedChatGate({
  agentName,
  projectPath,
  restoredSessionId,
}: PinnedChatGateProps): React.JSX.Element {
  const projectId = useRetainedChatProjectId(projectPath)
  // The exemption's inputs (capability, project id, Active) can land a
  // moment after the agent opens. Flipping to the slot then swaps the
  // inline pane for the retained one, a new message box under the person
  // who has started typing (the caret jumped to the start under lag).
  // Once the inline box has the caret or words, this visit
  // stays inline (today's fallback path); the next visit gets the slot.
  const inlineRef = useRef<HTMLDivElement | null>(null)
  const [holdInline, setHoldInline] = useState(false)
  let inline = projectId === null || holdInline
  if (!inline && inlineComposeInUse(inlineRef.current)) {
    inline = true
    setHoldInline(true)
  }

  if (inline || projectId === null) {
    return (
      <div ref={inlineRef} data-pinned-chat-inline="" style={{ display: 'contents' }}>
        <AgentChatPane
          agentName={agentName}
          projectPath={projectPath}
          restoredSessionId={restoredSessionId}
        />
      </div>
    )
  }
  return (
    <PinnedChatSlot
      projectId={projectId}
      agentName={agentName}
      projectPath={projectPath}
      restoredSessionId={restoredSessionId}
    />
  )
}

interface PinnedChatSlotProps extends PinnedChatGateProps {
  projectId: string
  /** The Chat tab's slot (default) or a Design tab's Chat column. */
  kind?: RetainedChatSlotKind
  /** Overrides the tab visibility (a Design tab hides its Chat column
   *  while the Chat tab is visible beside it). */
  visible?: boolean
}

/**
 * The portal target living in the tab tree. Registers its element +
 * visibility with the retained-chat store; mounting one IS the "visit"
 * gesture (a workspace is foregrounded ⇒ its tab tree — including the
 * pinned chat tab, even when a sibling tab is active — is mounted).
 * Unregisters on stash; the retained instance survives, re-parented to
 * the hidden host.
 */
export function PinnedChatSlot({
  projectId,
  agentName,
  projectPath,
  restoredSessionId,
  kind = 'chat',
  visible: visibleOverride,
}: PinnedChatSlotProps): React.JSX.Element {
  const tabVisible = useIsTabVisible()
  const visible = visibleOverride ?? tabVisible
  // Desktop mode: the kept chat is drawn outside the desktop's windows, so
  // the slot carries its window's front and GPU answers (true elsewhere).
  const [front, glSlot] = [useIsFrontWindow(), useDesktopGlSlot()]
  const elRef = useRef<HTMLDivElement | null>(null)

  useLayoutEffect(() => {
    const el = elRef.current
    if (!el) return
    useRetainedChatStore.getState().registerSlot(projectId, el, kind)
    return () => {
      useRetainedChatStore.getState().unregisterSlot(projectId, el)
    }
  }, [projectId, kind])

  // Declared AFTER registerSlot so the slot exists when visibility lands.
  useLayoutEffect(() => {
    const el = elRef.current
    if (!el) return
    useRetainedChatStore.getState().setSlotVisible(projectId, visible, el)
  }, [projectId, kind, visible])
  useLayoutEffect(() => {
    const el = elRef.current
    if (el) useRetainedChatStore.getState().setSlotWindow(projectId, el, front, glSlot)
  }, [projectId, kind, front, glSlot])

  // Visit = this workspace's exempt pinned chat was foregrounded.
  // Re-runs on prop churn only to keep the entry's props current
  // (recordVisit is an MRU move-to-front; the foreground workspace is
  // already at the front, so a late agentName resolve can't reorder).
  useEffect(() => {
    useRetainedChatStore.getState().recordVisit({
      projectId,
      projectPath,
      agentName,
      restoredSessionId,
    })
  }, [projectId, projectPath, agentName, restoredSessionId])

  return (
    <div
      ref={elRef}
      className="h-full w-full"
      data-pinned-chat-slot={projectId}
      data-pinned-chat-slot-kind={kind}
    />
  )
}

/** The layer the kept chats live in while the Agents page is drawn: in the
 *  window's first column, over its (empty) Chat tab body and under the dock
 *  and drop layers (pinnedChatPlace.ts). No `z-index`: it would shut in the
 *  dim of a dialog drawn in a chat, which lies over the whole window. */
export function PinnedChatStage(): React.JSX.Element {
  const elRef = useRef<HTMLDivElement | null>(null)
  useLayoutEffect(() => {
    const el = elRef.current
    if (!el || stageDisabled()) return
    useRetainedChatStore.getState().registerStage(el)
    return () => useRetainedChatStore.getState().unregisterStage(el)
  }, [])
  return <div ref={elRef} data-pinned-chat-stage="" className="absolute inset-0 overflow-hidden pointer-events-none" />
}

/**
 * Per-window host for the retained instances. Mounted once in App —
 * as the FIRST child of every top-level layout branch (default / focus
 * / settings), so React's index-based reconciliation keeps this
 * instance (and every retained pane under it) alive across layout-mode
 * switches. Host switches unmount it via `<App key={hostKey}>` and the
 * store resets via onActiveHostChange — background attachments never
 * span hosts.
 */
export function PinnedChatRetainer(): React.JSX.Element | null {
  const daemonOwnsChat = useServerSupports('daemon-pinned-chat')
  const isRemote = useRoom().scope.isRemote
  const entries = useRetainedChatStore((s) => s.entries)
  const mruOrder = useRetainedChatStore((s) => s.mruOrder)
  const slots = useRetainedChatStore((s) => s.slots)
  const stage = useRetainedChatStore((s) => s.stage)
  const activeIds = useActiveStore((s) => s.activeProjectIds)
  const projects = useProjectsStore((s) => s.projects)
  // State (not ref): the first retained entry can arrive before the
  // hidden host exists; the setState re-render re-parents it in.
  const [hiddenHost, setHiddenHost] = useState<HTMLDivElement | null>(null)

  const places = useMemo(() => new PinnedChatPlaces(stage), [stage])
  useLayoutEffect(() => places.follow(), [places])
  useLayoutEffect(() => guardOffWindowChats(), [])

  // Hidden host mirrors the FOREGROUND slot's box. Parked panes used to
  // measure the host's fixed 800×600 while the real content area was
  // e.g. 1400×900 — so every switch-away re-measured the pane against
  // wrong dimensions and every switch-back settled it again (the
  // workspace-switch zoom). Mirroring keeps a background pane's
  // measurements TRUE: when the window hasn't changed, foregrounding is
  // a pure re-parent — same dims, no resize, no scale settle — and its
  // background rendering is already pixel-correct for the switch. While
  // no slot is visible the last-known dims persist (they're still the
  // best estimate of the content area).
  const visibleSlotEl = useMemo(() => {
    for (const slot of slots.values()) {
      if (slot.visible) return slot.el
    }
    return null
  }, [slots])
  useEffect(() => {
    if (!hiddenHost || !visibleSlotEl) return
    const mirror = (width: number, height: number): void => {
      // A zero box is a measurement artifact (slot inside a hidden
      // pane-item mid-switch), never a real content size — keep the
      // last-known dims.
      if (width <= 0 || height <= 0) return
      hiddenHost.style.width = `${width}px`
      hiddenHost.style.height = `${height}px`
    }
    const rect = visibleSlotEl.getBoundingClientRect()
    mirror(rect.width, rect.height)
    const observer = new ResizeObserver((entries) => {
      const r = entries[0]?.contentRect
      if (r) mirror(r.width, r.height)
    })
    observer.observe(visibleSlotEl)
    return () => observer.disconnect()
  }, [hiddenHost, visibleSlotEl])

  // Cap growth input: workspaces pinned to the top of the Active
  // section (ActiveBar's sortPinnedFirst partition = manuallyActive ∩
  // canonical Active).
  const pinnedToTopCount = useMemo(
    () =>
      projects.filter((p) => p.manuallyActive !== 0 && activeIds.has(p.id))
        .length,
    [projects, activeIds],
  )

  const retained = useMemo(
    () =>
      daemonOwnsChat && !retentionDisabled()
        ? computeRetainedSet({
            mruOrder,
            activeProjectIds: activeIds,
            pinnedToTopCount,
            baseCap: isRemote ? BASE_RETAINED_CAP_REMOTE : BASE_RETAINED_CAP,
          })
        : [],
    [daemonOwnsChat, mruOrder, activeIds, pinnedToTopCount, isRemote],
  )

  // Active-section membership tracking: a workspace LEAVING the
  // canonical Active set is dropped from the visit order (its instance
  // already detached via computeRetainedSet's filter), so a later
  // re-JOIN does not auto-attach — only a fresh visit does. Boot
  // seeding does not spawn (prd-active-window-wake-and-reap-v1 §3.4).
  useEffect(() => {
    useRetainedChatStore.getState().pruneToActive(activeIds)
  }, [activeIds])

  // No seedBoot / Active-list warming here. Mounting AgentChatPane
  // POSTs ensure-pinned-chat; the Active row is display-only until a
  // visit (PinnedChatSlot recordVisit) or other need (activate then
  // ensure). Warm-last-N is a later slice.

  return (
    <>
      {/* Off-screen host for hidden retained panes — real dimensions so
          the grid keeps a valid layout while hidden. display:none is NOT used: the pane
          is deliberately kept rendering (viewport-windowed + memoized
          rows ⇒ cheap), which keeps activity detection live for
          background Active workspaces. The inline 800×600 is only the
          pre-first-measure fallback — the mirror effect above resizes
          this host to the foreground slot's box so parked panes always
          measure TRUE content-area dims. Resize safety while parked
          here: a hidden pane never claims active AND never emits
          resize at all (shouldEmitResize gates sendResize on
          visibility — a released session is unclaimed, so the daemon's
          first-resize-wins rule would otherwise accept our off-screen
          geometry). */}
      <div
        ref={setHiddenHost}
        aria-hidden
        inert
        data-pinned-chat-hidden-host
        style={{
          position: 'fixed',
          top: -9999,
          left: -9999,
          width: 800,
          height: 600,
          overflow: 'hidden',
          opacity: 0,
          pointerEvents: 'none',
        }}
      />
      {retained.map((projectId) => {
        const entry = entries.get(projectId)
        if (!entry) return null
        const slot = slots.get(projectId) ?? null
        return (
          <RetainedPaneBoundary key={projectId} projectId={projectId}>
            <RetainedPane
              entry={entry}
              slotEl={slot?.el ?? null}
              slotVisible={slot?.visible === true}
              slotFront={slot?.front !== false}
              slotGl={slot?.glSlot !== false}
              hiddenHost={hiddenHost}
              places={places}
            />
          </RetainedPaneBoundary>
        )
      })}
    </>
  )
}

interface RetainedPaneProps {
  entry: RetainedChatEntry
  slotEl: HTMLElement | null
  slotVisible: boolean
  /** Desktop mode: the slot's window is in front / may hold a GPU surface. */
  slotFront: boolean
  slotGl: boolean
  hiddenHost: HTMLElement | null
  places: PinnedChatPlaces
}

/** Memoised: a switch changes the slots of two chats, and the others must not
 *  draw again (a whole Thread and terminal each, for every chat kept). */
const RetainedPane = React.memo(function RetainedPane({
  entry,
  slotEl,
  slotVisible,
  slotFront,
  slotGl,
  hiddenHost,
  places,
}: RetainedPaneProps): React.ReactPortal {
  // The STABLE portal container — created once per retained instance,
  // physically re-parented between the slot and the hidden host. The
  // createPortal container argument never changes identity, so React
  // never remounts the pane across moves (the invariant the jsdom
  // portal-move test pins).
  const containerRef = useRef<HTMLDivElement | null>(null)
  if (containerRef.current === null) {
    const el = document.createElement('div')
    el.style.width = '100%'
    el.style.height = '100%'
    el.dataset.retainedChat = entry.projectId
    containerRef.current = el
  }

  useLayoutEffect(() => {
    const el = containerRef.current
    if (el) places.place(el, { slot: slotEl, visible: slotVisible, hiddenHost })
  }, [slotEl, slotVisible, hiddenHost, places])

  // Final removal on real unmount only (eviction / retainer teardown);
  // the re-parent effect above must never detach as a cleanup side
  // effect or every move would drop the DOM mid-commit.
  const placesRef = useRef(places)
  placesRef.current = places
  useLayoutEffect(() => {
    return () => {
      const el = containerRef.current
      if (!el) return
      placesRef.current.leave(el)
      el.remove()
    }
  }, [])

  return createPortal(
    <TabVisibilityContext.Provider value={slotVisible && slotEl !== null}>
      <FrontWindowContext.Provider value={slotFront}>
        <DesktopGlSlotContext.Provider value={slotGl}>
          <AgentChatPane
            agentName={entry.agentName}
            projectPath={entry.projectPath}
            restoredSessionId={entry.restoredSessionId}
            onDaemonSessionRemoved={() => {
              // Evict only when BACKGROUNDED (no slot): the next visit then
              // remounts fresh and ensure-pinned-chat find-or-spawns —
              // today's revisit behavior. A foreground pane (slot present)
              // stays mounted showing its idle/Retry state, exactly like
              // the non-retained pane does; evicting it would orphan the
              // slot (its visit already happened) and change behavior.
              const store = useRetainedChatStore.getState()
              if (!store.slots.has(entry.projectId)) store.evict(entry.projectId)
            }}
          />
        </DesktopGlSlotContext.Provider>
      </FrontWindowContext.Provider>
    </TabVisibilityContext.Provider>,
    containerRef.current,
  )
})

/** Crash containment: a retained pane crash must not take down the
 *  retainer (and every other retained chat) with it. Pattern:
 *  FocusErrorBoundary (App.tsx). Renders nothing on error — the slot
 *  shows empty until the workspace is re-visited after eviction. */
class RetainedPaneBoundary extends React.Component<
  { projectId: string; children: React.ReactNode },
  { error: Error | null }
> {
  state: { error: Error | null } = { error: null }
  static getDerivedStateFromError(error: Error): { error: Error } {
    return { error }
  }
  componentDidCatch(error: Error, info: React.ErrorInfo): void {
    console.error(
      `[pinned-retain] retained pane crashed (project ${this.props.projectId}):`,
      error,
      info.componentStack,
    )
    // Drop the broken instance from the retained set so the next visit
    // starts clean instead of re-rendering the crashed subtree forever.
    useRetainedChatStore.getState().evict(this.props.projectId)
  }
  render(): React.ReactNode {
    if (this.state.error) return null
    return this.props.children
  }
}
