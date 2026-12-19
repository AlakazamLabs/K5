// The agent row's right-click menu (Agents nav), in one place, so every
// form of the nav opens the same menu: the rows in the open sidebar, and
// the tiles of Desktop mode's sidebar (components/DesktopMode/
// DesktopSidebarTiles.tsx). Moved here from Sidebar.tsx unchanged; it
// reads the projects store when it opens, as the row's closure did.

import type React from 'react'
import { invoke } from '@tauri-apps/api/core'
import { emit } from '@tauri-apps/api/event'
import { useProjectsStore } from '@/stores/projects'
import { useSettingsStore } from '@/stores/settings'
import { useRemoveWorkspaceDialogStore } from '@/stores/remove-workspace-dialog'
import { RENAME_AGENT_MENU_ID, renameAgentMenuItem, useRenameAgentDialogStore } from '@/stores/rename-agent-dialog'
import { daemonCliPost } from '@/lib/daemon-cli'
import { showContextMenu } from '@/lib/context-menu'
import type { ContextMenuItemDef } from '@/stores/context-menu'
import { useConnectHostStore } from '@/stores/connect-host'
import { openableHosts } from '@/lib/voice-chat-only'
import { ADD_TO_HOME_MENU_ID } from '@/stores/add-to-home-dialog'
import { addAgentToHomeFromMenu } from '@/lib/add-to-home'
import { activeHomeHostKey } from '@/lib/home-address'
import { workspacePlacementMenuItems } from './workspace-menu-items'
import { usePageViewStore } from '@/stores/page-view'
import { startCloneTo, startCloneToThisComputer } from '@/lib/start-clone-to'
import { fetchClonePerms, pullAllowed, pushAllowed } from '@/lib/clone-permissions'
import { primaryScope } from '@/kessel/server-scope'
import { threadSumForProject, useUnreadStore } from '@/stores/unread'
import { MARK_ALL_READ_MENU_ID, markAllReadMenuItems, runMarkAllRead } from '@/lib/mark-all-read-menu'
import { agentMenuWithSettingsFirst } from '@/lib/agent-menu-order'
import { revealInFileManagerLabel } from '@/lib/reveal-label'
import { copyPathWithToast } from '@/lib/copy-path'
import { installedEditorsDefaultFirst } from '@/lib/installed-editors'
import { AGENT_SOUND_MENU_ID, agentSoundMenuItems, runAgentSoundPick } from '@/lib/agent-sound-menu'
import { RETIRE_AGENT_MENU_ID, retireAgentMenuItems } from '@/lib/agent-retire'
import { useRetireAgentDialogStore } from '@/stores/retire-agent-dialog'
import { canRetireNow } from '@/components/RetireAgentDialog/retire-rights'

export interface AgentRowMenuOptions {
  /** "New Worktree...": the nav that opened the menu shows its dialog. */
  onNewWorktree: (projectId: string, projectPath: string) => void
}

/** Open the agent row's menu for `projectId` and run what's picked. */
export async function openAgentRowMenu(e: React.MouseEvent, projectId: string, opts: AgentRowMenuOptions): Promise<void> {
  e.preventDefault()
  const project = useProjectsStore.getState().projects.find((p) => p.id === projectId)
  if (!project) return

  // Fetch installed editors for the submenu
  // Default editor (Settings → Defaults) first.
  const editors = await installedEditorsDefaultFirst()

  // Build menu items -- pin/Active sit above Open in [IDE] so the
  // day-to-day placement actions stay above the (often long) editor list.
  // thread-read-all-v1: "Mark all as read" while the row's badge has
  // unread (every Thread of the agent, for this login).
  const rowUnread = threadSumForProject(useUnreadStore.getState(), project.id)?.unread ?? 0
  // Workspace Settings first, always (agent-menu-order.ts), then its line.
  const menuItems: ContextMenuItemDef[] = agentMenuWithSettingsFirst('settings', [
    ...markAllReadMenuItems(primaryScope(), rowUnread, { separator: false }),
    { id: 'view-wiki', label: 'View Wiki' },
    // Your own sound for it, as its bell.
    ...agentSoundMenuItems(primaryScope(), project.id),
    { id: 'separator-settings', label: '', type: 'separator' },
    // Rename agent… — the agent's DISPLAY name only. The handle (the
    // address) and the folder never change from here. Disabled when
    // this window's server would refuse the write.
    renameAgentMenuItem(primaryScope()),
    { id: 'open-finder', label: revealInFileManagerLabel() },
    { id: 'copy-path', label: 'Copy path' },
    { id: 'focus-window', label: 'Open in Focus Window' },
    // Pin/Unpin, "Add to Home" right under it, then the Active Bar rows.
    ...workspacePlacementMenuItems(project),
  ])

  // Open in [IDE] — after pin/Active so a long editor list doesn't bury them.
  if (editors.length > 0) {
    menuItems.push({ id: 'separator-editors', label: '', type: 'separator' })
    for (const editor of editors) {
      menuItems.push({ id: `editor:${editor.id}`, label: `Open in ${editor.label}` })
    }
  }

  menuItems.push(
    { id: 'separator-wt', label: '', type: 'separator' },
    { id: 'new-worktree', label: 'New Worktree...' }
  )

  // "Clone to <host>" — migrate this LOCAL workspace onto a connected K2
  // Connect host. Only offered when we're on the local daemon (the
  // orchestration bundles + reads from the local machine first).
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
    { id: 'separator', label: '', type: 'separator' },
    ...retireAgentMenuItems(await canRetireNow(), !!project.retired),
    { id: 'remove', label: 'Remove Workspace' }
  )

  const clickedId = await showContextMenu(menuItems)

  if (clickedId === MARK_ALL_READ_MENU_ID) {
    void runMarkAllRead(primaryScope(), project.id, project.name)
  } else if (clickedId === AGENT_SOUND_MENU_ID) {
    runAgentSoundPick(primaryScope(), project.id)
  } else if (clickedId === 'settings') {
    useSettingsStore.getState().openSettings('projects', project.id)
  } else if (clickedId === RENAME_AGENT_MENU_ID) {
    useRenameAgentDialogStore.getState().open({
      projectId: project.id,
      projectPath: project.path,
      currentName: project.name,
      handle: project.handle ?? '',
    })
  } else if (clickedId === 'view-wiki') {
    usePageViewStore.getState().openWiki(project.path)
  } else if (clickedId === 'clone-here') {
    startCloneToThisComputer(project.path, project.name)
  } else if (clickedId?.startsWith('clone-to:')) {
    const hostId = clickedId.replace('clone-to:', '')
    const host = useConnectHostStore.getState().hosts.find((h) => h.id === hostId)
    if (host) void startCloneTo(project.path, project.name, host)
  } else if (clickedId === 'open-finder') {
    await invoke('projects_open_in_finder', { path: project.path })
  } else if (clickedId === 'copy-path') {
    await copyPathWithToast(project.path)
  } else if (clickedId === 'focus-window') {
    await invoke('projects_open_focus_window', { projectId: project.id })
  } else if (clickedId?.startsWith('editor:')) {
    const editorId = clickedId.replace('editor:', '')
    await invoke('projects_open_in_editor', { editorId, path: project.path })
  } else if (clickedId === 'new-worktree') {
    opts.onNewWorktree(project.id, project.path)
  } else if (clickedId === ADD_TO_HOME_MENU_ID) {
    // Homes are this device's view state: no daemon write, no refetch.
    // The row's host is the server this window was on when the menu
    // opened (a remote's own key, `local` for this computer) — the same
    // key Home's "This server" picker uses.
    addAgentToHomeFromMenu(activeHomeHostKey(activeHost), project)
  } else if (clickedId === 'toggle-pin') {
    await daemonCliPost(primaryScope(), 'projects/update', { id: projectId, pinned: project.pinned ? 0 : 1 })
    void emit('sync:projects').catch(() => {})
    await useProjectsStore.getState().fetchProjects()
  } else if (clickedId === 'toggle-active') {
    await daemonCliPost(primaryScope(), 'projects/update', { id: projectId, manuallyActive: project.manuallyActive ? 0 : 1 })
    void emit('sync:projects').catch(() => {})
    await useProjectsStore.getState().fetchProjects()
  } else if (clickedId === 'active-24h') {
    // Set lastInteractionAt to now — the Active Bar keeps projects with
    // interaction < 24hrs. projects_touch_interaction emitted no sync.
    await daemonCliPost(primaryScope(), 'projects/touch-interaction', { id: projectId })
    const store = useProjectsStore.getState()
    const updated = store.projects.map((p) =>
      p.id === projectId ? { ...p, lastInteractionAt: Math.floor(Date.now() / 1000) } : p
    )
    useProjectsStore.setState({ projects: updated })
  } else if (clickedId === RETIRE_AGENT_MENU_ID) {
    useRetireAgentDialogStore.getState().open(projectId)
  } else if (clickedId === 'remove') {
    useRemoveWorkspaceDialogStore.getState().open({
      projectId,
      projectName: project.name,
      projectPath: project.path,
    })
  }
}
