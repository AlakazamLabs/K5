// agent-switch-hotkey-speed-2026-12-05, fix F2: every workspace switch
// re-runs ensureSystemAgentTabs (after an agents/list round trip). When the
// Chat and Inbox tabs are already there, in order, it must not write a new
// `tabs` array: that re-rendered every tab subscriber and queued an autosave
// right after landing on the agent, with nothing changed.

import { describe, it, expect, beforeEach, vi } from 'vitest'
import { useTabsStore, type Tab } from './tabs'
import { __resetNamedChatTitleCachesForTests } from '@/lib/chat-session-tab'

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === 'k2so_agents_list') return []
    if (cmd === 'k2so_workspace_agent_display_name') return 'resolved-agent'
    return null
  }),
}))

function reset(): void {
  __resetNamedChatTitleCachesForTests()
  useTabsStore.setState({
    tabs: [],
    activeTabId: null,
    splitCount: 1,
    extraGroups: [],
    activeGroupIndex: 0,
  })
}

const titles = (): string[] => useTabsStore.getState().tabs.map((t) => t.title)

describe('ensureSystemAgentTabs on a workspace that already has them', () => {
  beforeEach(reset)

  it('keeps the same tabs array (no store write) when nothing changed', () => {
    useTabsStore.getState().ensureSystemAgentTabs('manager', '/tmp/proj', 'Manager')
    useTabsStore.getState().addTab('/tmp/proj', { title: 'Terminal 1' })
    expect(titles()).toEqual(['Chat', 'Inbox', 'Terminal 1'])
    const before = useTabsStore.getState().tabs

    const writes: Array<readonly Tab[]> = []
    const unsub = useTabsStore.subscribe((s, prev) => {
      if (s.tabs !== prev.tabs) writes.push(s.tabs)
    })
    useTabsStore.getState().ensureSystemAgentTabs('manager', '/tmp/proj', 'Manager')
    unsub()

    expect(writes).toEqual([])
    expect(useTabsStore.getState().tabs).toBe(before)
  })

  it('still writes the canonical order back when the system tabs are out of order', () => {
    useTabsStore.getState().ensureSystemAgentTabs('manager', '/tmp/proj', 'Manager')
    useTabsStore.getState().addTab('/tmp/proj', { title: 'Terminal 1' })
    // A half-migrated restore put a regular tab first.
    useTabsStore.setState((s) => ({ tabs: [s.tabs[2], s.tabs[0], s.tabs[1]] }))
    expect(titles()).toEqual(['Terminal 1', 'Chat', 'Inbox'])

    useTabsStore.getState().ensureSystemAgentTabs('manager', '/tmp/proj', 'Manager')
    expect(titles()).toEqual(['Chat', 'Inbox', 'Terminal 1'])
  })

  it('still writes when the agent changed (the pinned tab is reconciled)', () => {
    useTabsStore.getState().ensureSystemAgentTabs('manager', '/tmp/proj', 'Manager')
    const before = useTabsStore.getState().tabs
    useTabsStore.getState().ensureSystemAgentTabs('renamed', '/tmp/proj', 'Manager')
    const after = useTabsStore.getState().tabs
    expect(after).not.toBe(before)
    const chat = after[0]
    const item = Array.from(chat.paneGroups.values())[0].items[0]
    expect((item.data as { agentName: string }).agentName).toBe('renamed')
  })
})
