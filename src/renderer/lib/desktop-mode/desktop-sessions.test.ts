// Desktop mode with Sessions in the Thread on: which tabs are sessions in the
// Chat window rather than windows, and the gate that sends a request for a
// hidden session's window to the Chat window instead.

import { beforeEach, describe, expect, it, vi } from 'vitest'
import {
  chatWindowIds,
  chatWindowSessions,
  chatWindowTabs,
  couldBeSession,
  liveTabOfSaved,
  redirectHiddenSession,
  rosterPhase,
  sessionOfChatTab,
  setDesktopSessionRedirect,
  withoutHiddenTabs,
  type ChatWindowContext,
} from './desktop-sessions'
import { NO_HIDDEN, chatTabIdOf, hiddenSessionsOf } from '@/lib/sessions-in-thread'
import type { RosterRow } from '@/stores/session-roster'
import type { Item as PaneItem, SerializedTab, Tab } from '@/stores/tabs-types'
import { memoryDesktopBackend, setDesktopBackend, useDesktopModeStore } from '@/stores/desktop-mode'
import { useDesktopStackingStore } from '@/stores/desktop-stacking'
import { emptyDesktopState, type DesktopOp } from './types'
import { showWindow } from './window-actions'

function tab(id: string, items: PaneItem[], over: Partial<Tab> = {}): Tab {
  const pgId = (items[0]?.data as { terminalId?: string })?.terminalId ?? `pg-${id}`
  return { id, title: id, mosaicTree: pgId, paneGroups: new Map([[pgId, { id: pgId, items, activeItemIndex: 0 }]]), ...over } as Tab
}
const agentTerm = (pg: string): PaneItem => ({ id: `item-${pg}`, type: 'terminal', data: { terminalId: pg, cwd: '/work/website', command: 'claude' } }) as PaneItem
const shellTerm = (pg: string): PaneItem => ({ id: `item-${pg}`, type: 'terminal', data: { terminalId: pg, cwd: '/work/website', command: 'zsh' } }) as PaneItem
const row = (over: Partial<RosterRow>): RosterRow => ({
  address: null, handle: null, role: 'sidecar', cli: 'claude', preset: 'claude', state: 'idle', lastActiveAt: null,
  title: null, brief: null, conversationId: null, sessionId: null, agentName: 'tab-x', paneGroupId: null,
  worktree: null, branch: null, openedBy: null, attached: false, you: false, ...over,
})

const CHAT = tab('chat', [{ id: 'agent-chat', type: 'agent', data: { section: 'chat', agentName: 'p-website' } } as PaneItem], { isSystemAgent: true })
const SIDECAR = tab('s1', [agentTerm('pg1')])
const TREE = tab('s3', [agentTerm('pg3')])
const POPPED = tab('s4', [agentTerm('pg4')], { asTab: true })
const SHELL = tab('t1', [shellTerm('pg9')])
const FILE = tab('f1', [{ id: 'file-1', type: 'file-viewer', data: { filePath: '/work/website/README.md' } } as PaneItem])
const HIDDEN = hiddenSessionsOf([
  row({ role: 'main', agentName: 'p-website' }),
  row({ agentName: 'tab-pg1', paneGroupId: 'pg1' }),
  row({ agentName: 'tab-pg3', paneGroupId: 'pg3', role: 'worktree' }),
  row({ agentName: 'tab-pg4', paneGroupId: 'pg4' }),
])
const MAIN = [CHAT, SIDECAR, TREE, POPPED, SHELL, FILE]

describe('desktop sessions: one rule for which tabs live in the Chat window', () => {
  const STRANGER = tab('s7', [agentTerm('pg7')])
  const FRESH = tab('s8', [agentTerm('pg8')])
  const ALL = [...MAIN, STRANGER, FRESH]
  const ctx = (over: Partial<ChatWindowContext> = {}): ChatWindowContext => ({ chatTabId: 'chat', hidden: HIDDEN, phase: 'answered', isNew: () => false, ...over })
  const ids = (c: ChatWindowContext, tabs = ALL): string[] => [...chatWindowIds(tabs, c)].sort()

  it('guard: answered: the sessions it names; a tab opened since its answer at once; never the Chat tab, an "Open as a tab" session, a shell or a file', () => {
    expect(ids(ctx())).toEqual(['s1', 's3'])
    expect(ids(ctx({ isNew: (id) => id === 's8' }))).toEqual(['s1', 's3', 's8'])
    expect(withoutHiddenTabs(MAIN, chatWindowIds(MAIN, ctx())).map((t) => t.id)).toEqual(['chat', 's4', 't1', 'f1'])
    expect(chatWindowTabs(MAIN, 'chat', chatWindowIds(MAIN, ctx())).map((t) => t.id)).toEqual(['chat', 's1', 's3'])
  })

  it('guard: before the session list answers, every tab with an agent terminal is in the Chat window at once (no waiting, no window first)', () => {
    expect(ids(ctx({ hidden: NO_HIDDEN, phase: 'waiting' }))).toEqual(['s1', 's3', 's7', 's8'])
    expect(ALL.filter(couldBeSession).map((t) => t.id)).toEqual(['s1', 's3', 's7', 's8'])
  })

  it("guard: a heartbeat's terminal is no session of the Chat window, before or after the list answers", () => {
    const BEAT = tab('hb', [{ id: 'item-hb', type: 'terminal', data: { terminalId: 'pg-hb', cwd: '/work/website', command: 'claude', heartbeatName: 'nightly' } } as PaneItem])
    expect(couldBeSession(BEAT)).toBe(false)
    expect(ids(ctx({ hidden: NO_HIDDEN, phase: 'waiting' }), [CHAT, BEAT])).toEqual([])
    expect(ids(ctx({ isNew: () => true }), [CHAT, BEAT])).toEqual([])
  })

  it('guard: no answer at all (an error, or the wait ran out): windows again, since the Chat window has no rows to reach them by', () => {
    expect(ids(ctx({ hidden: NO_HIDDEN, phase: 'gone' }))).toEqual([])
    expect(rosterPhase({ loaded: false, error: null }, false)).toBe('waiting')
    expect(rosterPhase({ loaded: false, error: 'offline' }, false)).toBe('gone')
    expect(rosterPhase({ loaded: false, error: null }, true)).toBe('gone')
    expect(rosterPhase({ loaded: true, error: 'offline' }, true)).toBe('answered')
  })

  it('guard: switch off, or no Chat tab to show them in: nothing goes in (the same array)', () => {
    expect(ids(ctx({ chatTabId: null }))).toEqual([])
    expect(withoutHiddenTabs(MAIN, chatWindowIds(MAIN, ctx({ chatTabId: null })))).toBe(MAIN)
  })

  it("guard: a session the list doesn't show yet is still one the Chat window can swap to", () => {
    const sessions = chatWindowSessions(ALL, new Set(['s1', 's8']), HIDDEN)
    expect(sessions.agentNames.has('tab-pg8')).toBe(true)
    expect(sessionOfChatTab(FRESH, HIDDEN)).toEqual({ agentName: 'tab-pg8', paneGroupId: 'pg8' })
    // Nothing new: the list's own object.
    expect(chatWindowSessions(ALL, new Set(['s1']), HIDDEN)).toBe(HIDDEN)
  })

  it('guard: a workspace never opened here, read from its saved layout (flat items, a terminal named by its pane group), takes the same rule without throwing', () => {
    const saved: SerializedTab[] = [
      { id: 'chat', title: 'Chat', mosaicTree: 'a', isSystemAgent: true, paneGroups: { a: { id: 'a', activeItemIndex: 0, items: [{ id: 'agent-chat', type: 'agent', section: 'chat', agentName: 'p-website' }] } } },
      { id: 's1', title: 'reviewer', mosaicTree: 'pg1', paneGroups: { pg1: { id: 'pg1', activeItemIndex: 0, items: [{ id: 'item-pg1', type: 'terminal', paneGroupId: 'pg1', commandHint: 'claude' }] } } },
      { id: 'f1', title: 'README.md', mosaicTree: 'g', paneGroups: { g: { id: 'g', activeItemIndex: 0, items: [{ id: 'file-1', type: 'file-viewer', filePath: '/work/website/README.md' }] } } },
    ]
    const live = saved.map(liveTabOfSaved)
    expect(chatTabIdOf(live)).toBe('chat')
    expect(ids(ctx(), live)).toEqual(['s1'])
    expect(ids(ctx({ hidden: NO_HIDDEN, phase: 'waiting' }), live)).toEqual(['s1'])
  })
})

describe('desktop sessions: the gate', () => {
  const KEY = 'primary|p-website:w-1'
  const sent: DesktopOp[] = []
  const tabs = { getState: () => ({ tabs: MAIN, extraGroups: [], activeGroupIndex: 0, setActiveGroup: vi.fn(), setActiveTab: vi.fn(), setActiveTabInGroup: vi.fn() }) }
  const ctx = { room: { tabs } as never, key: KEY }

  beforeEach(() => {
    sent.length = 0
    const mem = memoryDesktopBackend()
    setDesktopBackend({
      load: mem.load,
      apply: async (k, t, ops) => {
        sent.push(...ops)
        return mem.apply(k, t, ops)
      },
    })
    useDesktopModeStore.setState({ desktops: { [KEY]: { state: emptyDesktopState(), revision: 0 } } })
    useDesktopStackingStore.setState({ stacks: {} })
  })

  it("guard: showWindow on a hidden session goes through the gate: nothing is placed for it", () => {
    const took: string[] = []
    const gate = (id: string): boolean => {
      if (id !== 's1') return false
      took.push(id)
      return true
    }
    setDesktopSessionRedirect(KEY, gate)
    showWindow(ctx, 's1')
    expect(took).toEqual(['s1'])
    expect(sent).toEqual([])
    expect(useDesktopStackingStore.getState().get(KEY).order).toEqual([])
    // Any other window opens as before.
    showWindow(ctx, 't1')
    expect(sent.map((o) => o.op === 'place' && o.id)).toEqual(['t1'])
    setDesktopSessionRedirect(KEY, null, gate)
  })

  it('guard: a layer takes back only its own gate; with none, nothing is taken', () => {
    const a = (): boolean => true
    const b = (): boolean => true
    setDesktopSessionRedirect(KEY, a)
    setDesktopSessionRedirect(KEY, b)
    setDesktopSessionRedirect(KEY, null, a)
    expect(redirectHiddenSession(KEY, 's1')).toBe(true)
    setDesktopSessionRedirect(KEY, null, b)
    expect(redirectHiddenSession(KEY, 's1')).toBe(false)
  })
})
