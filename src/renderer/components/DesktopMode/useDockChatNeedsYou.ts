// Desktop mode, both switches on: does the Chat app's dock item wear the
// needs-you mark? Its sessions live inside the Chat window, so one that waits
// on the person can't show through a window of its own. The Chat tab's status
// (its own chat session, its terminals, and those of every tab the Chat
// window holds, as the tab strip's pinned Chat sums its hidden sessions) says needs-you while the Chat window is
// minimised, waiting in the background or not the window in front: then the
// dock item lights. With the switch off it never does (nothing new is shown).

import { useMemo } from 'react'
import { createStore } from 'zustand/vanilla'
import type { ActivityViewStore, ScopeActivity } from '@/stores/activity'
import type { Room } from '@/stores/room'
import type { Tab, TerminalItemData } from '@/stores/tabs-types'
import type { DesktopState } from '@/lib/desktop-mode/types'
import { desktopWindowOf } from '@/lib/desktop-mode/apply-ops'
import { useTabStatus } from '@/components/TabBar/LiveTabStatus'
import type { StatusTerminal } from '@/components/TabBar/TabStatus'
import type { DesktopSessions } from './useDesktopSessions'

/** The terminals the Chat app's mark folds over, or null (switch off). */
export function chatDockTerminals(mainTabs: readonly Tab[], sessions: Pick<DesktopSessions, 'on' | 'chatTabId' | 'hiddenIds'>): StatusTerminal[] | null {
  if (!sessions.on || !sessions.chatTabId) return null
  const out: StatusTerminal[] = []
  for (const t of mainTabs) {
    if (t.id !== sessions.chatTabId && !sessions.hiddenIds.has(t.id)) continue
    for (const pg of t.paneGroups.values()) {
      for (const item of pg.items) {
        if (item.type !== 'terminal') continue
        const d = item.data as TerminalItemData
        out.push({ terminalId: d.terminalId, sessionId: d.sessionId, attachAgentName: d.attachAgentName })
      }
    }
  }
  return out
}

/** Read only with no room activity (never with the switch on in the app). */
const NO_ACTIVITY: ActivityViewStore = createStore<ScopeActivity>(
  () => ({ rows: new Map(), unseenDone: new Map(), supported: false, skewMs: 0 }) as unknown as ScopeActivity,
)

export function useDockChatNeedsYou(
  room: { activityView?: Room['activityView'] },
  sessions: DesktopSessions,
  mainTabs: readonly Tab[],
  state: DesktopState,
  focused: string | null,
): boolean {
  const { on, chatTabId, hiddenIds } = sessions
  const terminals = useMemo(() => chatDockTerminals(mainTabs, { on, chatTabId, hiddenIds }), [mainTabs, on, chatTabId, hiddenIds])
  const status = useTabStatus(room.activityView ?? NO_ACTIVITY, { terminals, chat: { projectId: sessions.ws?.projectId ?? null } })
  if (status?.status !== 'needs-you' || !chatTabId) return false
  const entry = desktopWindowOf(state, chatTabId)
  return !entry || entry.min === true || focused !== chatTabId
}
