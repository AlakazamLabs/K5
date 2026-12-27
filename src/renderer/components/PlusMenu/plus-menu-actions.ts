// What a pick in the + panel does, and the facts the panel is built from.
// One routing for both openers: the tab bar's + opens into its own column,
// the Desktop dock's + into column 0 (new tabs there are the desktop's
// windows), and the dock's drawer apps open as windows through its own
// `openApp`.

import type { Room } from '@/stores/room'
import { roomActiveProject, roomProjectForCwd } from '@/stores/room'
import { reportedSupports, scopeMayWrite } from '@/kessel/server-scope'
import { readProjectDefaultAgent, resolveAgentPreset } from '@/lib/agent-resolve'
import { usePresetsStore, type AgentPreset } from '@/stores/presets'
import { useSettingsStore } from '@/stores/settings'
import { useToastStore } from '@/stores/toast'
import { daemonCliPost } from '@/lib/daemon-cli'
import { isWebClient } from '@/lib/is-web'
import { isRemoteMacTmpPath } from '@/lib/remote-mac-tmp'
import { metaChordLabel } from '@/lib/shortcut-label'
import { effectiveKeybinding } from '@shared/hotkeys'
import { isMacPlatform } from '@/lib/desktop-chrome'
import type { PlusMenuInput } from './plus-menu-model'

/** Where a pick opens. */
export interface PlusTarget {
  /** The tab column new tabs go to. */
  group: number
  /** The folder new terminals, files and boards start in. */
  cwd: string
  /** Opens an `app:<x>` pick (the dock's drawer apps, as windows). */
  openApp?: (id: string) => void
}

/** The gates, read from the room's server each time the panel opens. */
export interface PlusGates {
  /** Open in sandbox takes the owner daemon token on the server
   *  (`sandbox/open`), so a room on another server never offers it; and
   *  only a server that says it can sandbox offers it. */
  canSandbox: boolean
  /** Mobile only where the room's server can run a device: never a dead tab. */
  mobile: boolean
  /** Desktop only where the room's server has the routes. */
  desktop: boolean
  /** Board: a server that lists the feature (never a guess while its list
   *  isn't known), where this login may create, and not the web client (no
   *  frame there). */
  board: boolean
}

export function plusGates(room: Room): PlusGates {
  return {
    canSandbox: scopeMayWrite(room.scope, 'sandbox/open') && room.scope.serverSupports('sandbox-microvm-v1'),
    mobile: room.scope.serverSupports('mobile-sim-v1'),
    desktop: room.scope.serverSupports('remote-desktop-v1'),
    board: !isWebClient() && reportedSupports(room.scope.hostKey, 'board-file-v1') && scopeMayWrite(room.scope, 'board/file/create'),
  }
}

/** The chord labels: ⌘T, ⌘N, ⇧⌘T and the Mobile chord (it follows the
 *  person's own binding). The room's shortcuts work in the tab view and in
 *  Desktop mode alike, so both openers show them. */
export function plusChords(): PlusMenuInput['chords'] {
  const combo = effectiveKeybinding(useSettingsStore.getState().keybindings, 'openMobile', isMacPlatform())
  return {
    terminal: metaChordLabel('Meta+T'),
    newFile: metaChordLabel('Meta+N'),
    defaultAgent: metaChordLabel('Shift+Meta+T'),
    mobile: (combo && metaChordLabel(combo)) || null,
  }
}

/** Same resolution as ⇧⌘T: this folder's workspace default, then the global
 *  default, then the first enabled preset. The folder is looked up in this
 *  room's project list only. */
export function defaultPresetIdForCwd(room: Room, cwd: string, presets: AgentPreset[]): string | null {
  const project = roomProjectForCwd(room, cwd) ?? roomActiveProject(room)
  return resolveAgentPreset(presets, useSettingsStore.getState().defaultAgent, readProjectDefaultAgent(project))?.id ?? null
}

export async function openPresetInSandbox(room: Room, presetId: string, projectPath: string, groupIndex: number): Promise<void> {
  try {
    const resp = await daemonCliPost<{ sessionId?: string; agentName?: string }>(room.scope, 'sandbox/open', {
      project_path: projectPath,
      preset_id: presetId,
    })
    if (!resp?.sessionId || !resp.agentName) {
      useToastStore.getState().addToast('Sandbox did not return a session', 'error')
      return
    }
    room.tabs.room.placeClickedSandboxTab({
      groupIndex,
      cwd: projectPath,
      sessionId: resp.sessionId,
      agentName: resp.agentName,
    })
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err)
    useToastStore.getState().addToast(message, 'error')
  }
}

/** Run one pick. `sandbox`: Option was held on the pick where a sandbox is
 *  possible, so a preset opens in a sandbox. */
export async function runPlusPick(room: Room, picked: string, target: PlusTarget, opts: { sandbox: boolean }): Promise<void> {
  const { group, cwd } = target
  const tabs = room.tabs.getState()
  if (picked.startsWith('app:')) {
    target.openApp?.(picked)
    return
  }
  if (picked === 'terminal') {
    tabs.addTabToGroup(group, cwd)
    return
  }
  if (picked === 'new-file') {
    void tabs.openUntitledDocument(cwd, group)
    return
  }
  if (picked === 'browser') {
    tabs.openUrlInNewTab('', group)
    return
  }
  if (picked === 'design') {
    // Always a new Design tab (many are allowed).
    tabs.openDesignTab(group)
    return
  }
  if (picked === 'board') {
    // The daemon names it (Untitled.k5board, Untitled-2.k5board, …) by a disk check, and the first bytes on disk
    // are a whole file; the name comes back. A refused create opens no tab, so there's nothing to lose.
    if (room.scope.isRemote && isRemoteMacTmpPath(cwd)) {
      useToastStore.getState().addToast(`Couldn’t make a board in ${cwd}: that’s a temporary folder on this computer, not on the server.`, 'error')
      return
    }
    try {
      const made = await daemonCliPost<{ path: string; name: string }>(room.scope, 'board/file/create', { dir: cwd })
      room.tabs.getState().setActiveGroup(group)
      room.tabs.getState().openFileAsTab(made.path)
    } catch (err) {
      useToastStore.getState().addToast(`Couldn’t make a board in ${cwd}: ${err instanceof Error ? err.message : String(err)}`, 'error')
    }
    return
  }
  if (picked === 'mobile') {
    // One device per workspace: focus its Mobile tab, or open one.
    tabs.openMobileTab(group)
    return
  }
  if (picked === 'desktop') {
    // A new Desktop tab every time: its pane picks the first desktop it shows.
    tabs.openDesktopTab(group)
    return
  }
  if (picked === 'changes') {
    // Also in a folder without git: the tab offers to initialize one.
    tabs.openChangesTab(cwd, group)
    return
  }
  if (picked.startsWith('preset:')) {
    const id = picked.slice('preset:'.length)
    if (opts.sandbox) {
      await openPresetInSandbox(room, id, cwd, group)
      return
    }
    void usePresetsStore.getState().launchPreset(room.tabs, id, cwd, 'tab', group)
  }
}
