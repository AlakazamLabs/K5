// The Chat tab's Sessions layer (Sessions in the Thread): an absolute layer
// over the main column's body, only for column 0, only with the workspace's
// switch on and the Chat tab active. It holds the floating Sessions pane in
// the free margin right of the Thread's message column, which never moves
// for it: 12px from the right edge, as tall as its rows, its middle 3/8 of
// the way down the chat area (from the header's button row to the column's
// foot, the same in every Thread, so a swap never moves it). A pane too tall
// for that slides up to 12px under the header's buttons, and it stops 12px
// above the column's foot (`useSessionsPanePlace`).
//
// The pane floats only while that margin fits it (`sessionsDockLayout`):
// Terminal, Chatter and Split views, Full width and narrow windows get the
// header's Sessions button instead, which opens the tray. So does a pane the
// person minimized (remembered per workspace on this computer).
//
// The layer itself never takes a click; only the pane does.

import { useCallback, useEffect, useRef, useState } from 'react'
import { SessionsTrayView } from './SessionsTray'
import { dockAnchor, dockKey, setDockEntry, setTrayOpen, setWindowShownSession, useSessionsDockStore, windowTitleSession } from '@/stores/sessions-dock'
import { useRoom } from '@/components/Room/RoomContext'
import { useSessionsWorkspace, type SessionsWorkspace } from './useSessionsInThread'
import { useSessionsModel } from './useSessionsModel'
import { useSessionsActions } from './useSessionsActions'
import { trayAnchorEdges } from './useDockMeasure'
import { useSessionsPanePlace } from './useSessionsPanePlace'
import { LetAdminAnswer } from './LetAdminAnswer'
import { SessionsPaneView } from './SessionsPane'
import { clearEndedSessions, refreshSessionRoster } from '@/stores/session-roster'
import { setSessionsPaneMinimized, useSessionsPaneMinimized, useSessionsViewing } from '@/stores/sessions-in-thread-prefs'
import { PANE_GAP, PANE_ROOM } from '@/lib/sessions-dock-layout'
import { SessionsPrimaryPicture } from './SessionsPrimaryPicture'

export function SessionsDock({
  cwd,
  chatActive,
  bodyTabId,
  shownName = null,
  primaryName = null,
}: {
  cwd: string
  /** The Chat tab is the main column's active tab. */
  chatActive: boolean
  bodyTabId: string | null
  /** The sidecar the Chat tab shows in place of the primary session (null:
   *  the primary). */
  shownName?: string | null
  /** The workspace agent's own name (the Thread header's): the Primary
   *  row's name and the title bar's while it is shown. */
  primaryName?: string | null
}): React.JSX.Element | null {
  const ws = useSessionsWorkspace(cwd)
  // With the switch off nothing below runs: no roster, no activity reads.
  if (!ws?.on || !chatActive) return null
  return <SessionsDockLive ws={ws} bodyTabId={bodyTabId} shownName={shownName} primaryName={primaryName} />
}

function SessionsDockLive({
  ws,
  bodyTabId,
  shownName,
  primaryName,
}: {
  ws: SessionsWorkspace
  bodyTabId: string | null
  shownName: string | null
  primaryName: string | null
}): React.JSX.Element | null {
  const room = useRoom()
  // The window's own room: the title bar names the session on screen.
  useEffect(() => {
    if (!room.isPrimary) return
    setWindowShownSession(windowTitleSession(shownName, primaryName))
    return () => setWindowShownSession(null)
  }, [room.isPrimary, shownName, primaryName])
  const on = true
  const projectId = ws.projectId
  const model = useSessionsModel(room, ws, on, primaryName)
  const viewing = useSessionsViewing(room.scope, projectId)
  const minimized = useSessionsPaneMinimized(room.scope, projectId)
  const [menuFor, setMenuFor] = useState<string | null>(null)
  const actions = useSessionsActions(room, ws, setMenuFor)
  const hostRef = useRef<HTMLDivElement>(null)
  const paneRef = useRef<HTMLElement>(null)
  const { m, mode, width, top, maxHeight } = useSessionsPanePlace(hostRef, paneRef, bodyTabId, minimized)
  const showPane = on && mode === 'pane'
  const key = projectId ? dockKey(room.scope.id, projectId) : null
  const trayOpen = useSessionsDockStore((s) => (key ? s.byKey[key]?.trayOpen === true : false))

  // Tell the headers whether to draw the Sessions button.
  useEffect(() => {
    if (!key) return
    setDockEntry(key, { mode, count: model.all.length, needsYou: model.needsYou })
  }, [key, mode, model.all.length, model.needsYou])
  useEffect(() => {
    if (!key) return
    return () => setDockEntry(key, null)
  }, [key])
  // The tray opened: a fresh list.
  useEffect(() => {
    if (trayOpen && projectId) void refreshSessionRoster(room.scope, projectId)
  }, [trayOpen, room.scope, projectId])
  const closeTray = useCallback(() => {
    if (!key) return
    const button = dockAnchor(key)
    setTrayOpen(key, false)
    button?.focus()
  }, [key])

  // The pane opened: a fresh list. It closed: forget the ended rows.
  useEffect(() => {
    if (!showPane || !projectId) return
    void refreshSessionRoster(room.scope, projectId)
    return () => clearEndedSessions(room.scope, projectId)
  }, [showPane, room.scope, projectId])

  const minimize = useCallback(() => {
    if (projectId) setSessionsPaneMinimized(room.scope, projectId, true)
  }, [room.scope, projectId])
  const restore = useCallback(() => {
    if (projectId) setSessionsPaneMinimized(room.scope, projectId, false)
    closeTray()
  }, [room.scope, projectId, closeTray])

  const shownAgent = viewing ?? model.primary?.agentName ?? null
  const workspaceName = ws.path.split('/').filter(Boolean).pop() ?? 'this workspace'
  const primaryPicture = useCallback(
    (size: number) => <SessionsPrimaryPicture address={model.primary?.address ?? null} cwd={ws.path} size={size} />,
    [model.primary?.address, ws.path],
  )
  return (
    <div ref={hostRef} className="pointer-events-none absolute inset-0" style={{ zIndex: 5 }} data-sessions-dock="">
      {showPane ? (
        <aside
          ref={paneRef}
          aria-label="Sessions"
          data-sessions-pane=""
          data-material="frost"
          data-k2-chamfer="surface"
          className="pointer-events-auto"
          style={{ top, right: PANE_GAP, width, maxHeight }}
        >
          <SessionsPaneView
            model={model}
            shownAgent={shownAgent}
            workspaceName={workspaceName}
            menuFor={menuFor}
            primaryPicture={primaryPicture}
            onPick={actions.pick}
            onMenu={(item) => void actions.menu(item)}
            onNew={() => void actions.newSession()}
            onMinimize={minimize}
            offer={<LetAdminAnswer scope={room.scope} projectId={projectId} needsYou={model.needsYou > 0} />}
          />
        </aside>
      ) : null}
      {!showPane && trayOpen && key ? (
        <SessionsTrayView
          model={model}
          shownAgent={shownAgent}
          workspaceName={workspaceName}
          primaryPicture={primaryPicture}
          anchor={anchorEdges(key)}
          onPick={(item) => {
            actions.pick(item)
            closeTray()
          }}
          onMenu={(item) => void actions.menu(item)}
          onNew={() => {
            closeTray()
            void actions.newSession()
          }}
          onClose={closeTray}
          onRestorePane={minimized && (m?.margin ?? 0) >= PANE_ROOM ? restore : undefined}
        />
      ) : null}
    </div>
  )
}

/** The on-screen button's right and bottom edges (CSS px), else the last
 *  good ones, else the window's top right. */
function anchorEdges(key: string): { right: number; bottom: number } {
  return trayAnchorEdges(key, dockAnchor(key))
}
