import React, { useState, useCallback, useMemo, useRef, useEffect } from 'react'
import { NAV_SECTION_HOVER_CLASS, NavCountTag, NavSectionChevron, NavSectionLabel } from './NavSection'
import { useProjectsStore } from '@/stores/projects'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { useSettingsStore } from '@/stores/settings'
import { SidebarCollapseButton } from './SidebarCollapseButton'
import { NAV_FOOTER_ROW_CLASS, NavFooterButton, NavFooterPlus } from './NavFooterButton'
import { ADD_MENU_LABEL, ADD_MENU_TITLE, AddMenu } from './add-menu'
import { useToastStore } from '@/stores/toast'
import { AgentStatusCluster } from '@/components/AgentStatus/AgentStatusCluster'
import { useAgentStatus } from '@/components/AgentStatus/useAgentStatus'
import { showsNeedsYouRing } from '@/lib/agent-status'
import { useTerminalSettingsStore } from '@/stores/terminal-settings'
import { useCommandPaletteStore } from '@/stores/command-palette'
import { useAddWorkspaceDialogStore } from '@/stores/add-workspace-dialog'
// Plan B — daemon-data writes (nav-visible / project pins / workspace
// delete) go through the host-aware `/cli/*` HTTP layer (the row's menu,
// with the host-only Tauri ops, is in agent-row-menu.ts).
import { daemonCliPost } from '@/lib/daemon-cli'
import { pickWorkspaceFolder } from '@/lib/pick-workspace-folder'
import { addWorkspaceWithIngest } from '@/lib/add-workspace'
import { SetupChecklist } from '@/components/SetupChecklist/SetupChecklist'
import ResizeHandle from './ResizeHandle'
import WorktreeDialog from './WorktreeDialog'
import { openAgentRowMenu } from './agent-row-menu'
import ProjectAvatar from './ProjectAvatar'
import PresenceWorkspaceAvatars from '@/components/Presence/PresenceWorkspaceAvatars'
import FocusGroupDropdown from './FocusGroupDropdown'
import { TAB_STRIP_HEIGHT } from '@/lib/tab-strip'
import { NAV_ROW_TEXT_INSET, RowDropLine, reorderedZoneIds, useRowDragReorder } from './row-drag-reorder'
import ActiveBar from './ActiveBar'
import { ShortcutRangeHint } from './ShortcutRangeHint'
import { NavProjectTags } from './NavProjectTags'
import { KeyCombo } from '@/components/KeySymbol'
import { primaryScope } from '@/kessel/server-scope'
import { useFirstRunStore } from '@/stores/first-run'
import { leadAgentOf, tourAgentRowId } from '@/lib/tours/first-agent'
import { GrokBotSidebarSection } from '@/components/GrokBots/GrokBotRows'
import { closeGrokChat } from '@/stores/grokbots'
import { closeHomeChat } from '@/stores/home-chat'
import { useRoomCovered } from '@/lib/room-covered'
import { WorkspaceThreadUnreadBadge } from '@/components/common/UnreadBadge'
import { workingAgents } from '@/lib/agent-retire'
import RetiredAgents from './RetiredAgents'
import { useTip } from '@/lib/tip'
import { showTitleIfCutOff } from '@/lib/cut-off-title'

// ── Nav-visible worktrees (DB-backed via workspace.navVisible field) ─────────

function patchWorkspaceNavVisible(worktreeId: string, visible: boolean): void {
  // Optimistically update the local store without a full refetch
  const state = useProjectsStore.getState()
  const updated = state.projects.map((p) => ({
    ...p,
    workspaces: p.workspaces.map((ws) =>
      ws.id === worktreeId ? { ...ws, navVisible: visible ? 1 : 0 } : ws
    ),
  }))
  useProjectsStore.setState({ projects: updated })
  // Persist to DB asynchronously. camelCase POST body; no cross-window
  // sync (the old `workspace_set_nav_visible` Tauri shim emitted none).
  daemonCliPost(primaryScope(), 'workspaces/set-nav-visible', { id: worktreeId, visible }).catch(() => {})
}

export function addNavWorktree(worktreeId: string): void {
  patchWorkspaceNavVisible(worktreeId, true)
}

export function removeNavWorktree(worktreeId: string): void {
  patchWorkspaceNavVisible(worktreeId, false)
}

// ── Agent status (the shared cluster) ───────────────────────────────────────

/** An Agents nav row with its status: the row shell (`row`) with the
 *  status cluster at the end of line 2 (working | heartbeat |
 *  status-or-live | number, plan-agent-status-unify-v1 §3.2) and the
 *  avatar's needs-you ring. The window server's rollup (RL1, daemon) plus
 *  this client's "not viewed" (RL11), read once: the cluster's triangle and
 *  the ring come from the same view, so they never disagree.
 *  `index` is the row's chord position (null = a list without chords: the
 *  column stays). `row` and `lead` (line 2's start: the tags) are elements
 *  the caller made, so a status change redraws only the shell and the
 *  cluster; the avatar, name and tags keep their elements and don't redraw. */
export function AgentRowStatus({
  projectId,
  path,
  heartbeatEnabled,
  index,
  row,
  lead,
}: {
  projectId: string
  path?: string
  heartbeatEnabled?: number
  index?: number | null
  row: Omit<AgentRowButtonProps, 'needsYou' | 'subline'>
  lead?: React.ReactNode
}): React.JSX.Element {
  const view = useAgentStatus(primaryScope(), { projectId, path, heartbeatEnabled })
  return (
    <AgentRowButton
      {...row}
      needsYou={showsNeedsYouRing(view)}
      subline={
        <>
          {lead}
          <AgentStatusCluster view={view} index={index} />
        </>
      }
    />
  )
}

// ── Single Workspace Item (worktreeMode === 0) ─────────────────────────────────

/** Exported for tests. */
export const NavWorktreeRow = React.memo(function NavWorktreeRow({
  worktreeId,
  projectId,
  branchName,
  isSelected,
  color,
  onClose,
}: {
  worktreeId: string
  projectId: string
  branchName: string
  isSelected: boolean
  color: string
  onClose: () => void
}): React.JSX.Element {
  const tip = useTip()
  const [hovered, setHovered] = useState(false)
  const setActiveWorkspace = useProjectsStore((s) => s.setActiveWorkspace)

  return (
    <>
      <NavRowDivider />
      <button
        // Like the agent row above it: the text never dims for being
        // unselected; hover and selection show in the background.
        className={`w-full flex items-center gap-2 px-3 text-left text-[11px] text-[var(--color-text-primary)] transition-colors cursor-default no-drag ${
          isSelected ? 'bg-white/[0.06]' : 'hover:bg-white/[0.04]'
        }`}
        style={{
          height: '32px',
          borderLeft: isSelected ? `2px solid ${color}` : '2px solid transparent',
        }}
        onClick={() => setActiveWorkspace(projectId, worktreeId)}
        onMouseEnter={() => setHovered(true)}
        onMouseLeave={() => setHovered(false)}
      >
        <svg className={`w-3.5 h-3.5 flex-shrink-0 ${isSelected ? 'text-[var(--color-accent)] opacity-80' : 'opacity-50'}`} viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round">
          <circle cx="4" cy="4" r="1.5" />
          <circle cx="12" cy="4" r="1.5" />
          <circle cx="4" cy="12" r="1.5" />
          <path d="M4 5.5v5M4 8h6c1.1 0 2-.9 2-2v-.5" />
        </svg>
        {/* The full name on hover when it is cut off, tips on or off. */}
        <span className="truncate flex-1" onMouseEnter={showTitleIfCutOff}>{branchName}</span>
        {hovered && (
          <button
            className="flex-shrink-0 flex h-4 w-4 items-center justify-center text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] hover:bg-[var(--color-wash-2)] transition-colors"
            onClick={(e) => { e.stopPropagation(); onClose() }}
            aria-label="Hide from nav"
            title={tip('Hide from nav')}
          >
            <svg width="8" height="8" viewBox="0 0 8 8" fill="none" stroke="currentColor" strokeWidth="1.5">
              <line x1="1" y1="1" x2="7" y2="7" />
              <line x1="7" y1="1" x2="1" y2="7" />
            </svg>
          </button>
        )}
      </button>
    </>
  )
})

// ── Shortcut badges (the pinned area's look; Home reuses them) ──────────────

/** How many rows a digit chord reaches with a badge (1–9). */
export const SHORTCUT_BADGE_LIMIT = 9

/** A nav row's position number on its second line — the digit of its
 *  1–9 chord. `index` is 0-based; nothing past the ninth row. `combo`
 *  paints the whole chord instead of the bare digit (the Home dropdown). */
export function ShortcutIndexBadge({ index, combo }: { index?: number; combo?: string }): React.JSX.Element | null {
  if (index === undefined || index < 0 || index >= SHORTCUT_BADGE_LIMIT) return null
  return (
    <span
      className="ml-auto -mr-1 text-[10px] font-mono text-[var(--color-text-muted)] tabular-nums flex-shrink-0 leading-none pl-2"
      data-shortcut-badge={index + 1}
    >
      {combo !== undefined ? <KeyCombo combo={combo} /> : index + 1}
    </span>
  )
}

/** A section header's modifier hint beside its count (e.g. `⌥⌘ 1-9`). */
export { ShortcutRangeHint }

// ── Agent row shell (one workspace / agent in the nav) ──────────────────────

/** The hairline between two nav rows. Each list wraps a row and the line
 *  under it in a `data-nav-row` box, so the styles can hide the lines that
 *  touch the selected row, as the tab strip does beside its selected tab
 *  (globals.css, "Row dividers beside the selected agent row"). */
export function NavRowDivider(): React.JSX.Element {
  return <div className="border-b border-[var(--color-border)]" data-row-divider="" />
}

/** The nav row every agent list paints: 32px avatar, name + presence on
 *  the first line, a 14px second line 2px below it (tags, working glyph,
 *  shortcut).
 *  Agents' `SingleProjectItem` and the Home roster both render through it
 *  so the two sidebars stay one look.
 *  The text never dims for being unselected: the name
 *  is primary text in every state, and the second line's muted text reads
 *  at the secondary tier at rest too (globals.css, `data-nav-agent-row`).
 *  Hover and selection show only through the background and the accent
 *  bar; `dimmed` is the one fade, for a row whose server is out of reach. */
export function AgentRowButton({
  isActive,
  color,
  avatar,
  name,
  nameMark,
  nameAside,
  subline,
  onClick,
  onContextMenu,
  title,
  dimmed = false,
  needsYou = false,
}: {
  isActive: boolean
  color: string
  avatar: React.ReactNode
  name: string
  /** A small mark right after the name (Home's pin). */
  nameMark?: React.ReactNode
  nameAside?: React.ReactNode
  subline?: React.ReactNode
  onClick: () => void
  onContextMenu: (e: React.MouseEvent) => void
  title?: string
  /** Muted (offline, gone, unreachable): the picture fades; the name in the secondary ink and the chip hold 4.5:1. */
  dimmed?: boolean
  /** The agent needs you: its avatar wears the steady needs-you ring
   *  (`showsNeedsYouRing` of the view its status cluster draws;
   *  globals.css, the needs-you ring). */
  needsYou?: boolean
}): React.JSX.Element {
  const tip = useTip()
  // The row's own tip, when it shows (the name's title steps aside for it).
  const rowTip = tip(title)
  const onNameEnter = (e: React.MouseEvent<HTMLElement>): void =>
    rowTip === undefined ? showTitleIfCutOff(e) : e.currentTarget.removeAttribute('title')
  return (
    <button
      className={`w-full flex items-stretch gap-2.5 px-3 py-2 text-left text-sm ${dimmed ? 'text-[var(--color-text-secondary)]' : 'text-[var(--color-text-primary)]'} transition-colors ${
        isActive ? 'bg-white/[0.06]' : 'hover:bg-white/[0.04]'
      }`}
      style={{
        borderLeft: isActive ? `2px solid ${color}` : '2px solid transparent'
      }}
      onClick={onClick}
      onContextMenu={onContextMenu}
      title={tip(title)}
      aria-current={isActive ? 'true' : undefined}
      data-agent-row=""
      data-nav-agent-row=""
      data-needs-you={needsYou ? '' : undefined} data-row-dimmed={dimmed ? '' : undefined}
    >
      <div className={`flex items-center flex-shrink-0 self-center${dimmed ? ' opacity-60' : ''}`} data-agent-row-avatar="">{avatar}</div>
      <div className="flex flex-col justify-center min-w-0 flex-1">
        <div className="flex items-center gap-2 w-full leading-4">
          {/* The full name on hover when it is cut off, tips on or off,
              unless the row shows its own tip: that one says what a click
              does or why it can't, so it is not hidden by the name. */}
          {nameMark ? (
            <span className="flex min-w-0 flex-1 items-center gap-1 leading-4">
              <span className="truncate leading-4" onMouseEnter={onNameEnter}>{name}</span>
              {nameMark}
            </span>
          ) : (
            <span className="truncate flex-1 leading-4" onMouseEnter={onNameEnter}>{name}</span>
          )}
          <span className="flex items-center">{nameAside}</span>
        </div>
        {/* Line 2 sits 2px below line 1 (`mt-0.5`): the
            tag, cluster and number read apart from the name and presence.
            16 + 2 + 14 = 32 = the avatar, so the row height holds. */}
        <div data-agent-row-line2="" className="mt-0.5 h-3.5 min-h-3.5 leading-none flex items-center gap-1">{subline}</div>
      </div>
    </button>
  )
}

type AgentRowButtonProps = React.ComponentProps<typeof AgentRowButton>

export function SingleProjectItem({
  project,
  isActive,
  onContextMenu,
  shortcutIndex,
  nameMark
}: {
  project: ReturnType<typeof useProjectsStore.getState>['projects'][number]
  isActive: boolean
  onContextMenu: (e: React.MouseEvent, projectId: string) => void
  shortcutIndex?: number
  /** A small mark right after the name (Home's pin). */
  nameMark?: React.ReactNode
}): React.JSX.Element {
  const setActiveWorkspace = useProjectsStore((s) => s.setActiveWorkspace)
  const activeWorkspaceId = useProjectsStore((s) => s.activeWorkspaceId)
  // Only poll git info for the active project to avoid hammering git on all repos
  const firstWorkspace = project.workspaces[0]
  const isItemActive = isActive && firstWorkspace && activeWorkspaceId === firstWorkspace.id

  // Worktrees visible in the nav for this project (DB-backed via navVisible field)
  const visibleWorktrees = useMemo(() =>
    (project.workspaces ?? []).filter((ws) => ws.type === 'worktree' && ws.navVisible === 1),
    [project.workspaces]
  )

  const handleClick = useCallback(() => {
    // Picking a K2 agent gives the main area back from a Grok Bot chat or
    // a Home chat (people and channels).
    closeGrokChat()
    closeHomeChat()
    if (firstWorkspace) {
      setActiveWorkspace(project.id, firstWorkspace.id)
    }
  }, [project.id, firstWorkspace, setActiveWorkspace])

  return (
    <div className="no-drag">
      <AgentRowStatus
        projectId={project.id}
        path={project.path}
        heartbeatEnabled={project.heartbeatEnabled}
        index={shortcutIndex ?? null}
        row={{
          isActive: !!isItemActive,
          color: project.color,
          onClick: handleClick,
          onContextMenu: (e) => onContextMenu(e, project.id),
          avatar: (
            <ProjectAvatar
              projectPath={project.path}
              projectName={project.name}
              projectColor={project.color}
              projectId={project.id}
              iconUrl={project.iconUrl}
              size={32}
            />
          ),
          name: project.name,
          nameMark,
          nameAside: (
            <>
              {/* thread-read-v1: this workspace's Threads, unread / waiting on you. */}
              <WorkspaceThreadUnreadBadge projectId={project.id} className="mr-1" />
              <PresenceWorkspaceAvatars path={project.path} />
            </>
          ),
        }}
        lead={<NavProjectTags workspaceId={project.id} />}
      />
      {visibleWorktrees.map((ws) => (
        <NavWorktreeRow
          key={ws.id}
          worktreeId={ws.id}
          projectId={project.id}
          branchName={(ws.name?.replace(/^agent\/[^/]+\//, '') || ws.branch || 'worktree')}
          isSelected={isActive && activeWorkspaceId === ws.id}
          color={project.color}
          onClose={() => removeNavWorktree(ws.id)}
        />
      ))}
    </div>
  )
}

// ── Sidebar ──────────────────────────────────────────────────────────────────

// ── Focus Group Selector ──────────────────────────────────────────────────────

type NavProject = ReturnType<typeof useProjectsStore.getState>['projects'][number]

/** The workspaces the nav's main list shows for a focus group pick (null =
 *  no group: all of them). Pinned ones never: they have the Pinned list.
 *  Ungrouped ones in every group view — 0.39.45 (GH #26): ungrouped
 *  projects (CLI-created, or onboarded against a focus-group name that
 *  doesn't exist) filtered out were unreachable from the nav entirely.
 *  The picker's counts use this too, so a count is what the list shows. */
export function navListedProjects<P extends Pick<NavProject, 'pinned' | 'focusGroupId' | 'retired'>>(
  projects: readonly P[],
  groupId: string | null,
): P[] {
  // Retired ones have their own section at the end of the list.
  const unpinned = workingAgents(projects).filter((p) => !p.pinned)
  if (groupId === null) return unpinned
  return unpinned.filter((p) => p.focusGroupId === groupId || p.focusGroupId == null)
}

/** The nav's top row, as on Home: the tab strip's height (`TAB_STRIP_HEIGHT`)
 *  with its bottom line, so its bottom edge lines up with the room's tab bar
 *  and the drawers' strips. The first row in the nav takes it: Pinned's
 *  header when agents are pinned, else the focus group picker's row, else
 *  the Workspaces header. Its contents sit centred in the fixed height. */
const NAV_TOP_ROW_CLASS = `flex ${TAB_STRIP_HEIGHT} flex-shrink-0 items-center border-b border-[var(--color-border)]`

/** `topRow`: nothing is pinned, so this row is the nav's top row. Under the
 *  pins it keeps its own padding. */
function FocusGroupSelector({ topRow }: { topRow: boolean }): React.JSX.Element {
  const tip = useTip()
  const projects = useProjectsStore((s) => s.projects)
  const focusGroups = useFocusGroupsStore((s) => s.focusGroups)
  const activeFocusGroupId = useFocusGroupsStore((s) => s.activeFocusGroupId)
  const setActiveFocusGroup = useFocusGroupsStore((s) => s.setActiveFocusGroup)
  const focusGroupsEnabled = useFocusGroupsStore((s) => s.focusGroupsEnabled)

  if (!focusGroupsEnabled) {
    return (
      <div className={`${topRow ? NAV_TOP_ROW_CLASS : 'pt-3 pb-2'} px-4 no-drag`} data-nav-top-row={topRow ? '' : undefined}>
        <span className="text-[11px] font-semibold tracking-wide text-[var(--color-text-muted)] uppercase">
          Workspaces
        </span>
      </div>
    )
  }

  return (
    <div
      className={`${topRow ? NAV_TOP_ROW_CLASS : 'flex items-center pt-3 pb-2'} gap-1.5 px-3 no-drag`}
      data-nav-picker-row=""
      data-nav-top-row={topRow ? '' : undefined}
    >
      <div className="flex-1 min-w-0">
        <FocusGroupDropdown
          fitRow={topRow}
          options={focusGroups.map((g) => ({
            id: g.id,
            name: g.name,
            color: g.color,
            count: navListedProjects(projects, g.id).length,
          }))}
          value={activeFocusGroupId}
          triggerCount={navListedProjects(projects, activeFocusGroupId).length}
          onChange={setActiveFocusGroup}
        />
      </div>
      <button
        className="flex-shrink-0 flex items-center gap-1 px-1.5 py-1 text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] hover:bg-white/[0.06] transition-colors cursor-pointer"
        onClick={() => useCommandPaletteStore.getState().toggle()}
        aria-label="Command Palette (⌘K)"
        title={tip('Command Palette (⌘K)')}
      >
        <svg className="w-3.5 h-3.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round">
          <circle cx="11" cy="11" r="8" />
          <line x1="21" y1="21" x2="16.65" y2="16.65" />
        </svg>
      </button>
    </div>
  )
}

// ── Sidebar ──────────────────────────────────────────────────────────────────

/** The nav's two reorderable lists. */
type NavZone = 'pinned' | 'unpinned'

export default function Sidebar(): React.JSX.Element {
  const projects = useProjectsStore((s) => s.projects)
  const storeActiveProjectId = useProjectsStore((s) => s.activeProjectId)
  // A row is selected only for what the main area shows: a Grok Bot or Home
  // chat covers the active workspace's room, and its own row is the
  // selected one then (lib/room-covered).
  const roomCovered = useRoomCovered()
  const activeProjectId = roomCovered ? null : storeActiveProjectId

  const reorderProjects = useProjectsStore((s) => s.reorderProjects)
  const focusGroupsEnabled = useFocusGroupsStore((s) => s.focusGroupsEnabled)
  const activeFocusGroupId = useFocusGroupsStore((s) => s.activeFocusGroupId)

  // 0.37.13 — Agents & Pinned section collapse + scroll.
  // Persists across launches via localStorage so users with many
  // workspaces don't have to re-collapse on every reopen.
  const [agentsPinnedCollapsed, setAgentsPinnedCollapsedRaw] = useState<boolean>(() => {
    try { return localStorage.getItem('k2so:sidebar:agentsPinnedCollapsed') === '1' }
    catch { return false }
  })
  const setAgentsPinnedCollapsed = useCallback((v: boolean | ((prev: boolean) => boolean)) => {
    setAgentsPinnedCollapsedRaw((prev) => {
      const next = typeof v === 'function' ? v(prev) : v
      try { localStorage.setItem('k2so:sidebar:agentsPinnedCollapsed', next ? '1' : '0') } catch { /* ignore */ }
      return next
    })
  }, [])

  // 0.39.0: retired forced floating of agent-mode workspaces to the top
  // (was a separate `agentProjects` zone above `pinnedProjects`). Agent-mode
  // workspaces now flow through the same Pinned / focus group / ungrouped
  // lists as any other workspace. Users pin manually if they want them
  // surfaced. Single-list-of-workspaces model end-to-end.
  const pinnedProjects = useMemo(() =>
    workingAgents(projects).filter((p) => p.pinned), [projects])

  const filteredProjects = useMemo(
    () => navListedProjects(projects, focusGroupsEnabled ? activeFocusGroupId : null),
    [projects, focusGroupsEnabled, activeFocusGroupId],
  )

  // The row the workspace tour opens (`data-tour="sidebar-agent"`): the lead
  // agent's when it's listed, else the first row shown (lib/tours/first-agent).
  const leadAgentId = useFirstRunStore((s) => leadAgentOf(s.entries[primaryScope().id]?.doc)?.id ?? null)
  const tourRowId = tourAgentRowId(
    [...(agentsPinnedCollapsed ? [] : pinnedProjects), ...filteredProjects].map((p) => p.id),
    leadAgentId,
  )

  // ── Nudge to enable focus groups at 10+ workspaces (every 3 hours) ──
  useEffect(() => {
    if (focusGroupsEnabled || projects.length < 10) return

    const NUDGE_KEY = 'k2so:focus-group-nudge-last'
    const THREE_HOURS = 3 * 60 * 60 * 1000
    const lastNudge = parseInt(localStorage.getItem(NUDGE_KEY) || '0', 10)
    const now = Date.now()

    if (now - lastNudge < THREE_HOURS) return

    localStorage.setItem(NUDGE_KEY, String(now))
    useToastStore.getState().addToast(
      `You have ${projects.length} workspaces. Enable Focus Groups to keep things organized.`,
      'info',
      8000,
      {
        label: 'Settings',
        onClick: () => useSettingsStore.getState().openSettings('projects'),
      }
    )
  }, [projects.length, focusGroupsEnabled])

  // ── Drag-to-reorder (shared with Home: same ghost, line, cursor) ──
  // Writes the daemon's canonical workspace order (`projects/reorder`,
  // optimistic in the store), the order Settings → Workspaces shows. A row
  // moves only within its own list: Pinned, or the list under the focus
  // group picker. Rows of other focus groups (not on screen) keep their
  // slots; moving a workspace into another group stays a Settings drop.
  const rowDrag = useRowDragReorder<NavZone>()
  const startRowDrag = rowDrag.onRowMouseDown
  const pinnedRef = useRef<HTMLDivElement>(null)
  const unpinnedRef = useRef<HTMLDivElement>(null)
  // The lists as painted, read at drop time (the closure is from mousedown).
  const zoneIdsRef = useRef<Record<NavZone, string[]>>({ pinned: [], unpinned: [] })
  zoneIdsRef.current = {
    pinned: pinnedProjects.map((p) => p.id),
    unpinned: filteredProjects.map((p) => p.id),
  }

  const handleProjectMouseDown = useCallback((
    e: React.MouseEvent,
    projectId: string,
    zone: NavZone,
    index: number,
  ) => {
    startRowDrag(e, {
      zone,
      index,
      container: () => (zone === 'pinned' ? pinnedRef : unpinnedRef).current,
      rowSelector: '[data-project-id]',
      // The pointer stays in the list's own panel: Pinned's section, or
      // the scrolling list under the focus group picker.
      bounds: () => (zone === 'pinned' ? pinnedRef : unpinnedRef).current?.closest('[data-nav-section], [data-agents-nav-list]') ?? null,
      onDrop: (_from, gap) => {
        const allIds = useProjectsStore.getState().projects.map((p) => p.id)
        const ids = reorderedZoneIds(allIds, zoneIdsRef.current[zone], projectId, gap)
        if (ids) void reorderProjects(ids)
      },
    })
  }, [startRowDrag, reorderProjects])

  // Worktree dialog state
  const [worktreeDialog, setWorktreeDialog] = useState<{
    projectId: string
    projectPath: string
  } | null>(null)


  const handleAddProject = useCallback(async () => {
    const folderPath = await pickWorkspaceFolder()
    if (!folderPath) return
    // Harness fan-out is off by default (canonical-agents PRD §4), so the
    // add has no destructive effects — no consent preview needed.
    useAddWorkspaceDialogStore.getState().open({
      path: folderPath,
      onConfirm: async ({ seedWiki, seedAgentsMd, fanout }) => {
        // The ingest after the add is best-effort and not awaited: a lost
        // ingest request never aborts the add or hides the new workspace.
        await addWorkspaceWithIngest(folderPath, { seedWiki, seedAgentsMd, fanout })
      },
    })
  }, [])

  // The row's menu (agent-row-menu.ts; Desktop mode's tiles open the same).
  const handleContextMenu = useCallback(
    (e: React.MouseEvent, projectId: string) =>
      openAgentRowMenu(e, projectId, {
        onNewWorktree: (id, path) => setWorktreeDialog({ projectId: id, projectPath: path }),
      }),
    []
  )

  return (
    <div className="relative flex flex-col h-full">
      <ResizeHandle />

      {/* Pinned workspaces — always visible above focus groups.
          0.37.13: collapsible header + inner scroll when > 10 items so the
          section doesn't push focus groups + active dock off-screen.
          0.39.0: agent-mode workspaces now flow through this single Pinned
          section (no dedicated Agents zone above). */}
      {pinnedProjects.length > 0 && (() => {
        const totalCount = pinnedProjects.length
        const SCROLL_THRESHOLD = 10
        const SCROLL_MAX_HEIGHT = 360 // ~7-8 items visible before scrolling
        const useScroll = totalCount > SCROLL_THRESHOLD
        return (
        <div data-nav-section="pinned">
          <button
            type="button"
            onClick={() => setAgentsPinnedCollapsed((v) => !v)}
            className={`${NAV_TOP_ROW_CLASS} no-drag w-full gap-1.5 px-4 text-left cursor-pointer ${NAV_SECTION_HOVER_CLASS}`}
            data-nav-top-row=""
            aria-expanded={!agentsPinnedCollapsed}
            aria-controls="sidebar-agents-pinned-content"
          >
            <NavSectionLabel>Pinned</NavSectionLabel>
            <NavCountTag count={totalCount} />
            <ShortcutRangeHint combo={useTerminalSettingsStore.getState().shortcutLayout === 'cmd-active-cmdshift-pinned' ? '⌥⌘ 1-9' : '⌘ 1-9'} />
            <span className="flex-1" />
            <NavSectionChevron collapsed={agentsPinnedCollapsed} />
          </button>
          <div
            id="sidebar-agents-pinned-content"
            data-nav-section-body=""
            style={{
              overflow: 'hidden',
              maxHeight: agentsPinnedCollapsed ? 0 : 1200,
              transition: 'max-height 0.2s ease',
            }}
          >
            <div style={useScroll ? { maxHeight: SCROLL_MAX_HEIGHT, overflowY: 'auto' } : undefined}>
          {/* Pinned zone — reorderable. 0.39.0: includes ALL pinned
              workspaces regardless of agentMode (the separate Agents
              zone above this was retired). */}
          <div ref={pinnedRef} className="relative" data-nav-rows="">
            <RowDropLine top={rowDrag.dropLineTop('pinned')} inset={NAV_ROW_TEXT_INSET} />
            {(() => {
              let flatIdx = 0
              return pinnedProjects.map((project, idx) => {
                const myStartIdx = flatIdx
                flatIdx += 1
                return (
              <div
                key={project.id}
                data-project-id={project.id}
                data-nav-row=""
                data-tour={project.id === tourRowId ? 'sidebar-agent' : undefined}
                style={{ opacity: rowDrag.isDragging('pinned', idx) ? 0.4 : 1 }}
                onMouseDown={(e) => handleProjectMouseDown(e, project.id, 'pinned', idx)}
                onClickCapture={rowDrag.onRowClickCapture}
              >
                <div>
                  <SingleProjectItem
                    project={project}
                    isActive={project.id === activeProjectId}
                    onContextMenu={handleContextMenu}
                    shortcutIndex={myStartIdx}
                  />
                </div>
              </div>
                )
              })
            })()}
          </div>
            </div>{/* scroll wrapper */}
          {/* The section's end rule: a row line, so it drops under a
              selected last pin like the lines between rows. It folds away
              with the pins: folded, the header's own bottom line closes
              the section (two lines would stack under it). */}
          <NavRowDivider />
          </div>{/* collapse wrapper */}
        </div>
        )
      })()}

      {/* Focus Group Selector (replaces branding area): the top row when
          nothing is pinned. */}
      <FocusGroupSelector topRow={pinnedProjects.length === 0} />

      {/* Workspace list */}
      <div className="flex-1 overflow-y-auto overflow-x-hidden py-1" data-agents-nav-list="">
        <div ref={unpinnedRef} className="relative" data-nav-rows="">
          <RowDropLine top={rowDrag.dropLineTop('unpinned')} inset={NAV_ROW_TEXT_INSET} />
          {filteredProjects.map((project, idx) => (
            <div
              key={project.id}
              data-project-id={project.id}
              data-nav-row=""
              data-tour={project.id === tourRowId ? 'sidebar-agent' : undefined}
              style={{ opacity: rowDrag.isDragging('unpinned', idx) ? 0.4 : 1 }}
              onMouseDown={(e) => handleProjectMouseDown(e, project.id, 'unpinned', idx)}
              onClickCapture={rowDrag.onRowClickCapture}
            >
              <SingleProjectItem
                project={project}
                isActive={project.id === activeProjectId}
                onContextMenu={handleContextMenu}
              />
              {idx < filteredProjects.length - 1 && <NavRowDivider />}
            </div>
          ))}
        </div>

        {filteredProjects.length === 0 && (
          <div className="px-3 py-6 text-center">
            <p className="text-xs text-[var(--color-text-muted)]">
              {projects.length === 0 ? 'No workspaces yet' : 'No workspaces in this group'}
            </p>
            <p className="text-xs text-[var(--color-text-muted)] mt-1 opacity-60">
              {projects.length === 0 ? 'Add a folder to get started' : 'Assign workspaces in Settings'}
            </p>
          </div>
        )}

        {/* Retired agents: folded, after the ones that work here. */}
        <RetiredAgents onContextMenu={handleContextMenu} />

        {/* Local Grok Bots (0.45.7): only when the server has Show on. */}
        <GrokBotSidebarSection />
      </div>

      {/* Active workspaces dock */}
      <ActiveBar />

      {/* Workspace limit warning */}
      {!focusGroupsEnabled && projects.length >= 15 && (
        <div className="px-3 py-2 border-t border-[var(--color-border)]">
          <p className="text-[10px] text-[var(--color-status-error-soft)] font-medium leading-snug">
            Too many workspaces without Focus Groups. Enable Focus Groups to organize your workspaces before adding more.{' '}
            <button
              className="underline text-[var(--color-status-error-soft)] hover:text-[var(--color-status-error-bright)] cursor-pointer"
              onClick={() => useSettingsStore.getState().openSettings('projects')}
            >
              Open Settings
            </button>
          </p>
        </div>
      )}

      {/* Setup checklist (renders nothing while off, hidden or finished) */}
      <SetupChecklist />

      {/* Add (Create an agent, Add Workspace) + collapse the nav */}
      <div className="p-3 border-t border-[var(--color-border)]" data-nav-footer="">
        <div className={NAV_FOOTER_ROW_CLASS}>
          <AddMenu
            addWorkspace={() => void handleAddProject()}
            trigger={(t) => (
              <NavFooterButton
                data-tour="sidebar-add"
                label={ADD_MENU_LABEL}
                title={ADD_MENU_TITLE}
                icon={<NavFooterPlus />}
                disabled={!focusGroupsEnabled && projects.length >= 15}
                {...t}
              />
            )}
          />
          <SidebarCollapseButton footer />
        </div>
      </div>

      {/* Worktree creation dialog */}
      {worktreeDialog && (
        <WorktreeDialog
          projectId={worktreeDialog.projectId}
          projectPath={worktreeDialog.projectPath}
          open={true}
          onClose={() => setWorktreeDialog(null)}
        />
      )}

    </div>
  )
}

