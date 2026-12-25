import { useCallback, useMemo } from 'react'
import { useProjectsStore, type ProjectWithWorkspaces } from '../../stores/projects'
import { useFocusGroupsStore } from '../../stores/focus-groups'
import { useSidebarStore } from '../../stores/sidebar'
import { useSettingsStore } from '../../stores/settings'
import { useActiveBarItems } from './ActiveBar'
import { useCommandPaletteStore } from '../../stores/command-palette'
import { useAddWorkspaceDialogStore } from '../../stores/add-workspace-dialog'
import { useRemoveWorkspaceDialogStore } from '../../stores/remove-workspace-dialog'
import { usePresenceStore, usersForWorkspace } from '../../stores/presence'
import { presenceDisplayName } from '../Presence/PresenceAvatar'
import { invoke } from '@tauri-apps/api/core'
import { addWorkspaceWithIngest } from '@/lib/add-workspace'
import { SetupChecklistRailButton } from '@/components/SetupChecklist/SetupChecklist'
import { showContextMenu } from '../../lib/context-menu'
import { AGENT_SOUND_MENU_ID, agentSoundMenuItems, runAgentSoundPick } from '../../lib/agent-sound-menu'
import { pickWorkspaceFolder } from '../../lib/pick-workspace-folder'
import { useConnectHostStore } from '../../stores/connect-host'
import { useProjectGroupsStore } from '@/stores/project-groups'
import { EMPTY_NAV_TAGS, navTagsTooltip } from '@/lib/nav-project-tags'
import { startCloneTo, startCloneToThisComputer } from '../../lib/start-clone-to'
import { fetchClonePerms, pullAllowed, pushAllowed } from '@/lib/clone-permissions'
import { openableHosts } from '@/lib/voice-chat-only'
import ProjectAvatar from './ProjectAvatar'
import { SidebarCollapseButton } from './SidebarCollapseButton'
import { ADD_MENU_TITLE, AddMenu } from './add-menu'
import { primaryScope } from '@/kessel/server-scope'
import { revealInFileManagerLabel } from '@/lib/reveal-label'
import { installedEditorsDefaultFirst } from '@/lib/installed-editors'
import { RETIRE_AGENT_MENU_ID, retireAgentMenuItems, workingAgents } from '@/lib/agent-retire'
import { useRetireAgentDialogStore } from '@/stores/retire-agent-dialog'
import { canRetireNow } from '@/components/RetireAgentDialog/retire-rights'
import { TAB_STRIP_HEIGHT } from '@/lib/tab-strip'
import { useTip } from '@/lib/tip'
import { useNeedsYouRing } from '@/components/AgentStatus/useNeedsYouRing'

const RAIL_WIDTH = 48

/** A collapsed rail's top row (Agents' and Home's): the tab strip's height
 *  (`TAB_STRIP_HEIGHT`) with its bottom line, as the open nav's top row,
 *  and » (open the nav) centred in it. » then sits on the same centre line
 *  as the tab strip's own », and the line runs on from the room's tab bar.
 *  The rail has no top padding, so nothing sits above it. */
export const RAIL_TOP_ROW_CLASS = `flex ${TAB_STRIP_HEIGHT} w-full flex-shrink-0 items-center justify-center border-b border-[var(--color-border)]`
/** The tiles rails' two-control rows (… and » at the top, search and + at
 *  the foot): ONE layout for both, so their controls share x positions:
 *  the tab strip's height, RAIL_PAIR_PAD_PX in from each side, each control
 *  centred in a 32px slot at its end (whatever its own width: Glass's
 *  frost buttons draw narrower). */
export const RAIL_PAIR_PAD_PX = 8
export const RAIL_PAIR_ROW_CLASS = `grid ${TAB_STRIP_HEIGHT} w-full flex-shrink-0 grid-cols-[32px_1fr_32px] items-center justify-items-center px-2 [&>:nth-child(2)]:col-start-3`
/** The top pair row: its line under it (the rails' top row line). */
export const RAIL_PAIR_TOP_CLASS = `${RAIL_PAIR_ROW_CLASS} border-b border-[var(--color-border)]`
/** The foot pair row, the top row mirrored: its line above it, the same
 *  colour, inset and length (Glass draws both short: data-rail-foot-row). */
export const RAIL_FOOT_ROW_CLASS = `${RAIL_PAIR_ROW_CLASS} border-t border-[var(--color-border)]`

export function ProjectIcon({
  project,
  isActive,
  onClick,
  onContextMenu,
  shortcutIndex,
  homeRailRow
}: {
  project: ProjectWithWorkspaces
  isActive: boolean
  onClick: () => void
  onContextMenu: (e: React.MouseEvent) => void
  shortcutIndex?: number
  /** On Home's rail: the row's address (`data-home-rail-row`), so a
   *  keyboard step can scroll it into view. */
  homeRailRow?: string
}): React.JSX.Element {
  const tip = useTip()
  const roster = usePresenceStore((s) => s.roster)
  const presenceSupported = usePresenceStore((s) => s.supported)

  // S6 — who's viewing this workspace (same path join as the sidebar's
  // avatar cluster; replaces the old +N/-N diff-count fragment).
  const usersHere = useMemo(
    () => usersForWorkspace(roster, project.path),
    [roster, project.path]
  )

  const projectTags = useProjectGroupsStore((s) => s.tagsByWorkspaceId[project.id] ?? EMPTY_NAV_TAGS)
  // The agent needs you: the steady ring around its avatar, as on its open
  // row (the same fold as the row's triangle; globals.css, the needs-you ring).
  const needsYou = useNeedsYouRing(primaryScope(), { projectId: project.id, path: project.path })

  // Build tooltip: "WorkspaceName • Sales, Ops • Alice, Bob" (or "5 here")
  const tooltipParts = [project.name]
  if (projectTags.length > 0) {
    tooltipParts.push(navTagsTooltip(projectTags))
  }
  if (presenceSupported && usersHere.length > 0) {
    tooltipParts.push(
      usersHere.length <= 3
        ? usersHere.map((u) => presenceDisplayName(u.user)).join(', ')
        : `${usersHere.length} here`
    )
  }
  const tooltip = tooltipParts.join(' \u2022 ')

  return (
    <button
      className={`no-drag relative flex items-center justify-center w-8 h-8 flex-shrink-0 transition-colors ${
        isActive
          ? 'bg-white/[0.12] text-[var(--color-text-primary)] icon-rail-active'
          : 'text-[var(--color-text-muted)] hover:bg-white/[0.06] hover:text-[var(--color-text-secondary)]'
      }`}
      style={
        isActive
          ? ({ '--accent-color': project.color } as React.CSSProperties)
          : undefined
      }
      onClick={onClick}
      onContextMenu={onContextMenu}
      aria-label={tooltip}
      title={tip(tooltip)}
      aria-current={isActive ? 'true' : undefined}
      data-home-rail-row={homeRailRow}
      data-rail-needs-you={needsYou ? '' : undefined}
    >
      <ProjectAvatar
        projectPath={project.path}
        projectName={project.name}
        projectColor={project.color}
        projectId={project.id}
        iconUrl={project.iconUrl}
        size={20}
      />
      {shortcutIndex !== undefined && shortcutIndex <= 9 && (
        <span className="absolute bottom-0 right-0.5 text-[7px] font-mono text-[var(--color-text-muted)] opacity-50 leading-none">
          {shortcutIndex}
        </span>
      )}
    </button>
  )
}

export default function IconRail(): React.JSX.Element {
  const tip = useTip()
  const projects = useProjectsStore((s) => s.projects)
  const activeProjectId = useProjectsStore((s) => s.activeProjectId)
  const setActiveProject = useProjectsStore((s) => s.setActiveProject)

  const expand = useSidebarStore((s) => s.expand)

  const focusGroupsEnabled = useFocusGroupsStore((s) => s.focusGroupsEnabled)
  const activeFocusGroupId = useFocusGroupsStore((s) => s.activeFocusGroupId)
  const activeProjects = useActiveBarItems()

  // Zone 1: Pinned (manually pinned by the user). Pre-0.39.0 we
  // auto-pinned every agent-mode workspace (Custom + K2 Agent) to
  // the top regardless of user intent. 0.39.0 retires that — users
  // can still pin any workspace including agent-mode ones, but the
  // forced top placement is gone. Unpinned agent-mode workspaces
  // flow through Zone 2 / Zone 3 like any other workspace.
  const pinnedProjects = useMemo(() =>
    workingAgents(projects).filter((p) => p.pinned), [projects])
  const topSection = pinnedProjects

  // Zone 2: Workspaces in current focus group (unpinned). Post-0.39.0
  // unpinned agent-mode workspaces appear here, not force-pinned to
  // Zone 1.
  const filteredProjects = useMemo(() => {
    const unpinned = workingAgents(projects).filter((p) => !p.pinned)
    if (!focusGroupsEnabled || activeFocusGroupId === null) return unpinned
    // 0.39.45 (GH #26): ungrouped projects (focusGroupId = null) render
    // in EVERY group view — filtering them out made CLI-created
    // workspaces unreachable from the nav entirely.
    return unpinned.filter(
      (p) => p.focusGroupId === activeFocusGroupId || p.focusGroupId == null,
    )
  }, [projects, focusGroupsEnabled, activeFocusGroupId])

  const handleAddProject = useCallback(async () => {
    const folderPath = await pickWorkspaceFolder()
    if (!folderPath) return
    // Harness fan-out is off by default (canonical-agents PRD §4), so the
    // add has no destructive effects — no consent preview needed. The
    // confirmation dialog simply names the workspace before committing.
    useAddWorkspaceDialogStore.getState().open({
      path: folderPath,
      onConfirm: async ({ seedWiki, seedAgentsMd, fanout }) => {
        // The add, then the skill write right away (so the user sees it
        // without restarting K2). The ingest is best-effort and not awaited.
        await addWorkspaceWithIngest(folderPath, { seedWiki, seedAgentsMd, fanout })
      },
    })
  }, [])

  const handleProjectClick = useCallback(
    (projectId: string) => {
      setActiveProject(projectId)
    },
    [setActiveProject]
  )

  const handleContextMenu = useCallback(
    async (e: React.MouseEvent, projectId: string) => {
      e.preventDefault()
      const project = projects.find((p) => p.id === projectId)
      if (!project) return

      // Fetch installed editors
      // Default editor (Settings → Defaults) first.
      const editors = await installedEditorsDefaultFirst()

      const menuItems: Array<{ id: string; label: string; type?: string }> = [
        { id: 'settings', label: 'Workspace Settings' },
        { id: 'separator-settings', label: '', type: 'separator' },
        { id: 'expand', label: 'Expand Sidebar' },
        { id: 'separator', label: '', type: 'separator' },
        { id: 'open-finder', label: revealInFileManagerLabel() },
        { id: 'focus-window', label: 'Open in Focus Window' },
        ...agentSoundMenuItems(primaryScope(), projectId),
      ]

      if (editors.length > 0) {
        menuItems.push({ id: 'separator-editors', label: '', type: 'separator' })
        for (const editor of editors) {
          menuItems.push({ id: `editor:${editor.id}`, label: `Open in ${editor.label}` })
        }
      }

      // "Clone to <host>" — migrate this LOCAL workspace onto a connected K2
      // Connect host. Only offered when we're currently on the local daemon
      // (the orchestration bundles + reads from the local machine first).
      // On a REMOTE host the direction flips: "Clone to This Computer"
      // pulls the remote workspace home (0.40.22, clone-pull.ts).
      const { activeHost, hosts } = useConnectHostStore.getState()
      // 0.46.0 clone permissions (whoami): hide what the gate would refuse.
      const clonePerms = await fetchClonePerms(primaryScope(), activeHost === 'local' ? 'local' : activeHost.id)
      if (activeHost === 'local' && hosts.length > 0 && pushAllowed(clonePerms)) {
        menuItems.push({ id: 'separator-clone', label: '', type: 'separator' })
        // §8.2: never a Voice & Chat only server.
        for (const host of openableHosts(hosts)) {
          menuItems.push({ id: `clone-to:${host.id}`, label: `Clone to ${host.label}` })
        }
      } else if (activeHost !== 'local' && pullAllowed(clonePerms)) {
        menuItems.push({ id: 'separator-clone', label: '', type: 'separator' })
        menuItems.push({ id: 'clone-here', label: 'Clone to This Computer' })
      }

      menuItems.push(
        { id: 'separator2', label: '', type: 'separator' },
        ...retireAgentMenuItems(await canRetireNow(), !!project.retired),
        { id: 'remove', label: 'Remove Workspace' }
      )

      const clickedId = await showContextMenu(menuItems)

      if (clickedId === 'settings') {
        useSettingsStore.getState().openSettings('projects', projectId)
      } else if (clickedId === AGENT_SOUND_MENU_ID) {
        runAgentSoundPick(primaryScope(), projectId)
      } else if (clickedId === 'clone-here') {
        startCloneToThisComputer(project.path, project.name)
      } else if (clickedId?.startsWith('clone-to:')) {
        const hostId = clickedId.replace('clone-to:', '')
        const host = useConnectHostStore.getState().hosts.find((h) => h.id === hostId)
        if (host) void startCloneTo(project.path, project.name, host)
      } else if (clickedId === 'expand') {
        expand()
      } else if (clickedId === 'open-finder') {
        await invoke('projects_open_in_finder', { path: project.path })
      } else if (clickedId === 'focus-window') {
        await invoke('projects_open_focus_window', { projectId: project.id })
      } else if (clickedId?.startsWith('editor:')) {
        const editorId = clickedId.replace('editor:', '')
        await invoke('projects_open_in_editor', { editorId, path: project.path })
      } else if (clickedId === RETIRE_AGENT_MENU_ID) {
        useRetireAgentDialogStore.getState().open(projectId)
      } else if (clickedId === 'remove') {
        // Open the teardown confirmation dialog; it handles the actual
        // removeProject call after the user picks a mode (or deregister-only).
        useRemoveWorkspaceDialogStore.getState().open({
          projectId,
          projectName: project.name,
          projectPath: project.path,
        })
      }
    },
    [projects, expand]
  )

  return (
    <div
      data-material="tile"
      className="flex flex-col items-center h-full bg-[var(--color-bg-surface)] border-r border-[var(--color-border)] pb-2 flex-shrink-0"
      // Desktop mode's shell may widen it for the window buttons (--k2-rail-w).
      style={{ width: `var(--k2-rail-w, ${RAIL_WIDTH}px)` }}
      data-nav-rail=""
    >
      {/* Top row: » (open the nav), lined up with the tab strip's ». */}
      <div className={RAIL_TOP_ROW_CLASS} data-rail-top-row="">
        <SidebarCollapseButton />
      </div>

      {/* Zone 1: Pinned (0.39.0: agent-mode workspaces flow through here
          as manual pins, not auto-promoted as a separate section) */}
      {topSection.length > 0 && (
        <div className="flex flex-col items-center gap-0.5 pt-2 pb-1.5 w-full">
          {topSection.map((project, i) => (
            <ProjectIcon
              key={project.id}
              project={project}
              isActive={project.id === activeProjectId}
              onClick={() => handleProjectClick(project.id)}
              onContextMenu={(e) => handleContextMenu(e, project.id)}
              shortcutIndex={i + 1}
            />
          ))}
          <div className="w-6 border-b border-[var(--color-border)] mt-1" />
        </div>
      )}

      {/* Search / Focus Group button */}
      <button
        data-material="frost"
        data-frost-shape="round"
        data-nav-control=""
        className={`no-drag flex items-center justify-center w-8 h-8 flex-shrink-0 text-[var(--color-text-muted)] hover:text-[var(--color-text-secondary)] hover:bg-white/[0.06] transition-colors mb-1${topSection.length > 0 ? '' : ' mt-2'}`}
        onClick={() => useCommandPaletteStore.getState().toggle()}
        aria-label="Search Workspaces (⌘K)"
        title={tip('Search Workspaces (⌘K)')}
      >
        <svg className="w-3.5 h-3.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round">
          <circle cx="11" cy="11" r="8" />
          <line x1="21" y1="21" x2="16.65" y2="16.65" />
        </svg>
      </button>

      {/* Zone 2: Workspaces in focus group */}
      <div className="flex-1 flex flex-col items-center gap-0.5 overflow-y-auto overflow-x-hidden w-full">
        {filteredProjects.map((project) => (
          <ProjectIcon
            key={project.id}
            project={project}
            isActive={project.id === activeProjectId}
            onClick={() => handleProjectClick(project.id)}
            onContextMenu={(e) => handleContextMenu(e, project.id)}
          />
        ))}
      </div>

      {/* Zone 3: Active — capped + scrollable so a long active set does not
          overflow the rail or steal space from the focus-group list above. */}
      {activeProjects.length > 0 && (
        <div className="flex flex-col items-center gap-0.5 pt-1.5 w-full flex-shrink min-h-0 max-h-[40%] overflow-y-auto overflow-x-hidden">
          <div className="w-6 border-b border-[var(--color-border)] mb-1 flex-shrink-0" />
          {activeProjects.map((project, i) => (
            <ProjectIcon
              key={project.id}
              project={project}
              isActive={project.id === activeProjectId}
              onClick={() => handleProjectClick(project.id)}
              onContextMenu={(e) => handleContextMenu(e, project.id)}
              shortcutIndex={i + 1}
            />
          ))}
        </div>
      )}

      {/* Add (Create an agent, Add Workspace). The rail is one icon wide; » is in the top row. */}
      <div className="flex flex-col items-center mt-1 flex-shrink-0" data-nav-rail-actions="">
        <SetupChecklistRailButton />
        <AddMenu
          addWorkspace={() => void handleAddProject()}
          trigger={(t) => (
            <button
              {...t}
              type="button"
              data-tour="sidebar-add"
              data-material="frost"
              data-frost-shape="round"
              data-nav-control=""
              className="no-drag flex items-center justify-center w-8 h-8 flex-shrink-0 text-[var(--color-text-muted)] hover:text-[var(--color-text-secondary)] hover:bg-white/[0.06] transition-colors"
              title={tip(ADD_MENU_TITLE)}
              aria-label={ADD_MENU_TITLE}
            >
              <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                <path strokeLinecap="round" strokeLinejoin="round" d="M12 4v16m8-8H4" />
              </svg>
            </button>
          )}
        />
      </div>
    </div>
  )
}
