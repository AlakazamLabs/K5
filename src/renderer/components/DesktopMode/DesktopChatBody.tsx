// Desktop mode, both switches on: the Chat window's body. The same pieces as
// the tab view's Chat tab (TerminalArea's main column): the retained bodies
// (`TabBodies`, the Chat tab's and each hidden session's, one shown, the
// rest display:none and still mounted, so a session keeps its terminal,
// Thread and scroll), the swap (`useSessionsBody`) and the Sessions layer
// (`SessionsDock`): the floating pane while the WINDOW's margin fits it, else
// the header's Sessions button and its tray. A session's terminal is mounted
// here only: its tab is no window of its own.

import { useMemo } from 'react'
import { useRoom } from '@/components/Room/RoomContext'
import { TabBodies } from '@/components/Terminal/TabBodies'
import { useSessionsBody } from '@/components/SessionsPane/useSessionsBody'
import { SessionsDock } from '@/components/SessionsPane/SessionsDock'
import { chatWindowTabs } from '@/lib/desktop-mode/desktop-sessions'
import type { HiddenSessions } from '@/lib/sessions-in-thread'
import type { Tab } from '@/stores/tabs-types'

export function DesktopChatBody({
  chatTabId,
  cwd,
  mainTabs,
  hiddenIds,
  sessions,
  isLoaded,
  visible,
}: {
  chatTabId: string
  cwd: string
  /** The room's main strip, every tab (the hidden ones included). */
  mainTabs: readonly Tab[]
  hiddenIds: ReadonlySet<string>
  /** What it swaps between: the session list's, and its tabs the list
   *  doesn't show yet. */
  sessions: HiddenSessions
  isLoaded: (tabId: string) => boolean
  /** The Chat window can be seen (placed, not minimised, not wholly
   *  covered): only then does it draw its Sessions layer (the tray floats
   *  over everything). */
  visible: boolean
}): React.JSX.Element {
  const room = useRoom()
  const tabs = useMemo(() => chatWindowTabs(mainTabs, chatTabId, hiddenIds), [mainTabs, chatTabId, hiddenIds])
  // Always as if the Chat tab were active: the window IS the Chat tab, so
  // focusing another window never changes what it shows.
  const { bodyTabId, swappedTabId, swap, primaryName } = useSessionsBody(room, 0, cwd, tabs, chatTabId, sessions)
  return (
    <div className="relative h-full w-full overflow-hidden" data-desktop-chat-body="">
      <TabBodies tabs={tabs} bodyTabId={bodyTabId} swappedTabId={swappedTabId} isLoaded={isLoaded} swap={swap} visible={visible} />
      <SessionsDock cwd={cwd} chatActive={visible} bodyTabId={bodyTabId} shownName={swap?.name ?? null} primaryName={primaryName} />
    </div>
  )
}
