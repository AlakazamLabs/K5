// Desktop mode with the workspace's "Sessions in the Thread" switch on too:
// the agent sessions aren't windows on the desktop. They live in the Chat
// window instead, which swaps its body between the agent's own chat and
// each session, as the Chat tab does in the tab view.
//
// Which tabs those are is ONE rule, `belongsInChat`, read by the window
// layer, the dock, the narrow strip, Overview and the gate alike. It is
// answered at once from the tab itself, before the session list arrives:
//
//   - a main strip tab with an agent terminal in it (not a heartbeat's, not
//     the Chat tab, not pinned, not "Open as a tab") is a session: it mounts in the Chat
//     window the first time it is drawn, so a session just started never
//     flashes a window of its own and nothing is written for it;
//   - the session list (the roster) only refines that: a tab it lists as a
//     session (the tab strip's own rule, `lib/sessions-in-thread.ts`) stays;
//     an agent tab it doesn't list, once it has answered, is a window (a
//     tab opened since its first answer gets a short grace to be listed,
//     and one the person is looking at then comes up as a window);
//   - with no answer at all (a server that never answers, or an error), the
//     Chat window has no rows to reach them by, so past `ROSTER_WAIT_MS`
//     they are windows again;
//   - split column tabs stay where the person put them, as in the tab view.
//
// A tab in the Chat window is no window, no dock item, no tab in the narrow
// strip, no box in Overview and no count. Its saved window (if it has one)
// stays in the shared layout as it is: nothing is written, moved or closed
// for it. Anything that would bring its window up brings the Chat window up
// showing it instead (`setDesktopSessionRedirect`).

import { NO_HIDDEN, sessionOfHiddenTab, type HiddenSessions } from '@/lib/sessions-in-thread'
import { isAgentPtyTerminalItem } from '@/lib/chat-session-tab'
import { agentNameForTerminal } from '@/stores/activity'
import type { Item, SerializedTab, Tab, TerminalItemData } from '@/stores/tabs-types'

/** How long the session list may take to answer before the Chat window's
 *  sessions are drawn as windows instead (it has no rows to reach them by). */
export const ROSTER_WAIT_MS = 2500

/** How long a tab opened after the list's first answer counts as a session
 *  the list doesn't show yet (the list follows a new session well within
 *  it). */
export const NEW_SESSION_GRACE_MS = 2500

/** Where the session list stands: not answered yet, answered, or given up
 *  on (an error with no answer, or the wait ran out). */
export type RosterPhase = 'waiting' | 'answered' | 'gone'

export function rosterPhase(entry: { loaded: boolean; error: string | null }, waitedOut: boolean): RosterPhase {
  if (entry.loaded) return 'answered'
  return entry.error !== null || waitedOut ? 'gone' : 'waiting'
}

export interface ChatWindowContext {
  /** The pinned Chat tab (null: the switch is off, or there is none, and
   *  nothing goes into it). */
  chatTabId: string | null
  /** The sessions the list names (the tab strip's rule). */
  hidden: HiddenSessions
  phase: RosterPhase
  /** Opened since the list's last answer, within the grace. */
  isNew: (tabId: string) => boolean
}

/** An agent session's terminal: an agent terminal that isn't a heartbeat's
 *  (a heartbeat is no session of the Chat window, as in the strip's rule). */
function isSessionTerminal(item: Item): boolean {
  return isAgentPtyTerminalItem(item) && !(item.data as TerminalItemData).heartbeatName
}

/** Could this main strip tab be a session? A session terminal in it, and
 *  none of the strip rule's exceptions. Files, browsers, plain terminals
 *  and heartbeats never are. */
export function couldBeSession(tab: Tab): boolean {
  if (tab.isSystemAgent || tab.isPinnedFile || tab.isPinnedDesign || tab.isPinnedMobile || tab.asTab) return false
  for (const pg of tab.paneGroups.values()) for (const item of pg.items) if (isSessionTerminal(item)) return true
  return false
}

/** THE rule: does this main strip tab live in the Chat window? */
export function belongsInChat(tab: Tab, ctx: ChatWindowContext): boolean {
  if (!ctx.chatTabId || tab.id === ctx.chatTabId || !couldBeSession(tab)) return false
  if (sessionOfHiddenTab(tab, ctx.hidden)) return true
  if (ctx.phase === 'waiting') return true
  if (ctx.phase === 'gone') return false
  return ctx.isNew(tab.id)
}

const NO_IDS: ReadonlySet<string> = Object.freeze(new Set<string>())

/** Ids of the main strip's tabs that live in the Chat window. */
export function chatWindowIds(mainTabs: readonly Tab[], ctx: ChatWindowContext): ReadonlySet<string> {
  if (!ctx.chatTabId) return NO_IDS
  const ids = new Set<string>()
  for (const t of mainTabs) if (belongsInChat(t, ctx)) ids.add(t.id)
  return ids.size === 0 ? NO_IDS : ids
}

/** The tabs drawn as windows: every tab but those in the Chat window (the
 *  same array when there are none). */
export function withoutHiddenTabs<T extends { id: string }>(tabs: readonly T[], ids: ReadonlySet<string>): readonly T[] {
  if (ids.size === 0) return tabs
  const out = tabs.filter((t) => !ids.has(t.id))
  return out.length === tabs.length ? tabs : out
}

/** The bodies the Chat window holds: the Chat tab's own, then each
 *  session's, in the strip's order. Each stays mounted there while its
 *  session runs (one shown at a time). */
export function chatWindowTabs(mainTabs: readonly Tab[], chatTabId: string, ids: ReadonlySet<string>): Tab[] {
  return mainTabs.filter((t) => t.id === chatTabId || ids.has(t.id))
}

/** A tab's session: the list's, else its first agent terminal's (a session
 *  the list doesn't show yet). */
export function sessionOfChatTab(tab: Tab, hidden: HiddenSessions): { agentName: string; paneGroupId: string } | null {
  const listed = sessionOfHiddenTab(tab, hidden)
  if (listed) return listed
  for (const [pgId, pg] of tab.paneGroups) {
    for (const item of pg.items) {
      if (isSessionTerminal(item)) return { agentName: agentNameForTerminal(item.data as TerminalItemData), paneGroupId: pgId }
    }
  }
  return null
}

/** The sessions the Chat window swaps between: the list's, and those of
 *  its tabs the list doesn't show yet (so a session just started can be
 *  shown at once). The list's own object when it already names them all. */
export function chatWindowSessions(mainTabs: readonly Tab[], ids: ReadonlySet<string>, hidden: HiddenSessions): HiddenSessions {
  const paneGroups = new Set(hidden.paneGroups)
  const agentNames = new Set(hidden.agentNames)
  let added = false
  for (const t of mainTabs) {
    if (!ids.has(t.id) || sessionOfHiddenTab(t, hidden)) continue
    const s = sessionOfChatTab(t, NO_HIDDEN)
    if (!s) continue
    paneGroups.add(s.paneGroupId)
    agentNames.add(s.agentName)
    added = true
  }
  return added ? { paneGroups, agentNames } : hidden
}

/** A saved tab (a workspace not opened in this window yet) read as a live
 *  one: its pane groups as a Map, and each saved item as an item with its
 *  fields under `data` (a terminal's id is its pane group's). */
export function liveTabOfSaved(t: SerializedTab): Tab {
  const paneGroups = new Map(
    Object.entries(t.paneGroups ?? {}).map(([pgId, pg]) => {
      const items = (pg?.items ?? []).map((it) => {
        const flat = it as unknown as Record<string, unknown>
        const data = it.type === 'terminal' ? { ...flat, terminalId: (flat.paneGroupId as string | undefined) ?? pgId } : { ...flat }
        return { id: it.id, type: it.type, data } as unknown as Item
      })
      return [pgId, { id: pg?.id ?? pgId, items, activeItemIndex: pg?.activeItemIndex ?? 0 }]
    }),
  )
  return { ...t, isSystemAgent: t.isSystemAgent ?? false, paneGroups } as unknown as Tab
}

/** A gate per desktop (store key): true when it took the id (a tab in the
 *  Chat window, shown there), false to go on as usual. */
type Redirect = (id: string) => boolean

const redirects = new Map<string, Redirect>()

/** The windows layer sets its gate while both switches are on; null takes
 *  it back (only its own: another layer may have set one since). */
export function setDesktopSessionRedirect(key: string, fn: Redirect | null, mine?: Redirect): void {
  if (fn) redirects.set(key, fn)
  else if (!mine || redirects.get(key) === mine) redirects.delete(key)
}

/** Ask the desktop's gate: true when `id` lives in the Chat window and was
 *  shown there instead. */
export function redirectHiddenSession(key: string, id: string): boolean {
  return redirects.get(key)?.(id) ?? false
}
