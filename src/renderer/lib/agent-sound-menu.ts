// "Mute this agent's sounds" / "Unmute this agent's sounds" in an agent's
// right-click menu (0.47.7): your own choice for it, the same one its bell and Settings → Notifications show.
// Nothing on a server without per-person sounds, or before your choices there
// were read.

import type { ContextMenuItemDef } from '@/stores/context-menu'
import type { ServerScope } from '@/kessel/server-scope'
import { NOTIFY_SOUND_FEATURE, agentSoundOn, mySounds, setAgentSound } from '@/stores/my-sounds'

export const AGENT_SOUND_MENU_ID = 'agent-sound'

export function agentSoundMenuItems(scope: ServerScope, projectId: string): ContextMenuItemDef[] {
  if (!scope.serverSupports(NOTIFY_SOUND_FEATURE)) return []
  const on = agentSoundOn(mySounds(scope.id), projectId)
  if (on === null) return []
  return [{ id: AGENT_SOUND_MENU_ID, label: on ? 'Mute this agent’s sounds' : 'Unmute this agent’s sounds', tooltip: 'Only for you' }]
}

/** Flip it, from the menu's pick. */
export function runAgentSoundPick(scope: ServerScope, projectId: string): void {
  const on = agentSoundOn(mySounds(scope.id), projectId)
  if (on !== null) void setAgentSound(scope, projectId, !on)
}
