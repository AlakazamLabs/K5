// An agent tile: the bar with the agent's picture, the view picker and the
// view's bell and search (TileBarTools), over the view it picks
// (DashboardAgentTile). Viewers can switch views too: it changes nothing on
// the server.
//
// The Projects page's tile (ProjectAgentTile) keeps its view per project
// (tile-view.ts). Another place that shows one agent the same way hands in
// its own view, the first lookup, "activate" and the session to attach: the
// same bar and body, so a change here changes both.

import type React from 'react'
import { SessionWritesContext } from '@/components/SessionView/session-writes'
import { useState } from 'react'
import { useAgentDisplayName } from '@/components/AgentPane/useAgentDisplayName'
import { useRoom } from '@/components/Room/RoomContext'
import { PaneChrome } from './PaneChrome'
import { TileBarTools, tileToolsPlace } from './TileBarTools'
import {
  DashboardAgentTile,
  TilePicture,
  TileViewMenu,
  TileViewPicker,
  useAgentTileAddr,
  useTileView,
  type TermPhase,
  type TileViewHow,
} from './DashboardAgentTile'
import type { TileView } from './tile-view'
import type { ProjectDefaultView, ProjectGroupMemberInfo } from './projects-api'

export interface AgentTileFrameProps {
  workspaceId: string
  member: ProjectGroupMemberInfo | null
  dashboardId: string
  initialPhase: TermPhase
  /** The agent's name until its server answers with its own. */
  title: string
  view: TileView
  /** `how`: picked with a click (a press behind it) or from the keyboard. */
  onView: (next: TileView, how?: TileViewHow) => void
  shortcutNum?: number
  readOnly: boolean
  focused: boolean
  onClose: () => void
  onHeaderMouseDown?: (e: React.MouseEvent) => void
  /** The open/attach ⇒ activate gesture (default: this window's server's). */
  activate?: (workspaceId: string) => void
  /** Still checking: the tile asks for its session itself (default: the
   *  caller's batch answers it). */
  lookUp?: boolean
  /** Another session of the agent to attach (a sidecar or a heartbeat that
   *  asks), and its name for the bar ("website · reviewer"). */
  session?: { agentName: string; name: string | null } | null
  /** Before the picture (an arrow back). */
  before?: React.ReactNode
  /** Said in place of "asleep" and Wake when the session isn't running. */
  notRunning?: React.ReactNode
  /** false: no message box under the terminal (Thread and Chatter keep theirs). */
  terminalComposeBar?: boolean
  /** false: nothing the person does reaches the session; default true. */
  takesInput?: boolean
  /** false: no message box anywhere; default true. */
  composeBars?: boolean
  /** false: showing it doesn't size the session to this tile; default true. */
  syncSizeOnShow?: boolean
  /** true: while it takes no input the terminal is a picture under a clear
   *  layer; default false. */
  pictureWhenShut?: boolean
  /** The person's choices of the terminal, counted: each claims its size. */
  claimOn?: number
  /** The person's choice of the terminal stands: it holds the size. */
  claimHeld?: boolean
  /** A link in the tile took the person elsewhere. */
  onLeave?: () => void
}

export function AgentTileFrame({
  workspaceId,
  member,
  dashboardId,
  initialPhase,
  title,
  view,
  onView,
  shortcutNum,
  readOnly,
  focused,
  onClose,
  onHeaderMouseDown,
  activate,
  lookUp,
  session,
  before,
  notRunning,
  terminalComposeBar,
  takesInput,
  composeBars,
  syncSizeOnShow,
  pictureWhenShut,
  claimOn,
  claimHeld,
  onLeave,
}: AgentTileFrameProps): React.JSX.Element {
  const addr = useAgentTileAddr(workspaceId, member)
  // The bar names the agent as its Thread header and the tile's body do
  // (live on a rename); `title` is the project's snapshot until then.
  const name = useAgentDisplayName(useRoom(), member?.path ?? null) ?? title
  // "asleep" after the name (the owner's mockup), a moon when the bar is
  // tight; the body reports it, a local wake included.
  const [asleep, setAsleep] = useState(initialPhase.kind === 'dormant')
  const picture = <TilePicture name={name} addr={addr} />
  return (
    <PaneChrome
      title={session?.name ? `${name} · ${session.name}` : name}
      // A tile that says why it isn't running says it in the body only.
      asleep={asleep && !notRunning}
      shortcutNum={shortcutNum}
      readOnly={readOnly}
      focused={focused}
      onClose={onClose}
      onHeaderMouseDown={onHeaderMouseDown}
      lead={before ? <span className="flex items-center">{before}{picture}</span> : picture}
      picker={<TileViewPicker view={view} onView={onView} />}
      pickerCompact={<TileViewMenu view={view} onView={onView} />}
      tools={member && tileToolsPlace(view) ? <TileBarTools view={view} workspaceId={workspaceId} name={name} /> : undefined}
      tileView={view}
    >
      {/* No message box anywhere: nothing of the person's is sent from the
          tile's views (the Thread's own sends neither). */}
      <SessionWritesContext.Provider value={composeBars !== false}>
      <DashboardAgentTile
        workspaceId={workspaceId}
        member={member}
        dashboardId={dashboardId}
        initialPhase={initialPhase}
        view={view}
        addr={addr}
        onAsleep={setAsleep}
        activate={activate}
        lookUp={lookUp}
        attachAgentName={session?.agentName}
        sessionName={session?.name ?? null}
        notRunning={notRunning}
        terminalComposeBar={terminalComposeBar}
        takesInput={takesInput}
        composeBars={composeBars}
        syncSizeOnShow={syncSizeOnShow}
        pictureWhenShut={pictureWhenShut}
        claimOn={claimOn}
        claimHeld={claimHeld}
        onLeave={onLeave}
      />
      </SessionWritesContext.Provider>
    </PaneChrome>
  )
}

/** The Projects page's tile: its view is this person's switch for this
 *  project, else the agent's or the project's default (tile-view.ts). */
export function ProjectAgentTile({
  groupId,
  defaultView,
  ...rest
}: Omit<AgentTileFrameProps, 'view' | 'onView'> & { groupId: string; defaultView: ProjectDefaultView | undefined }): React.JSX.Element {
  const [view, setView] = useTileView(groupId, rest.workspaceId, defaultView)
  return <AgentTileFrame {...rest} view={view} onView={setView} />
}
