// @vitest-environment jsdom
//
// Where the held-docs button lives: only on the rightmost column's bar (the
// workspace's top-right), just right of split, before Remove column. And it
// costs the bar nothing: a change in the feed never redraws the tab bar.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
const h = vi.hoisted(() => ({ fetch: vi.fn() }))
vi.mock('@/lib/held-docs/held-docs-source', () => ({ fetchHeldDocs: h.fetch }))

if (typeof Element !== 'undefined' && typeof Element.prototype.scrollIntoView !== 'function') {
  Element.prototype.scrollIntoView = () => {}
}

import { TabBar } from '@/components/TabBar/TabBar'
import { useTabsStore, type Item, type PaneGroup, type Tab } from '@/stores/tabs'
import { useProjectsStore } from '@/stores/projects'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { setPerfCountSink } from '@/lib/perf/perf-count'
import { heldDocsKey, resetHeldDocsFeedForTests, useHeldDocsFeed, setHeldDocsFirstReadMsForTests } from '@/stores/held-docs-feed'
import { primaryScope } from '@/kessel/server-scope'

function termTab(id: string): Tab {
  const item: Item = { id: `${id}-item`, type: 'terminal', data: { terminalId: `t-${id}`, cwd: '/ws', command: 'claude', sessionId: `s-${id}` } } as Item
  const pg: PaneGroup = { id: `${id}-pg`, items: [item], activeItemIndex: 0 }
  return { id, title: `Tab ${id}`, mosaicTree: pg.id, paneGroups: new Map([[pg.id, pg]]) }
}

const flush = async (): Promise<void> => {
  await act(async () => {
    for (let i = 0; i < 5; i++) await Promise.resolve()
  })
}

let counts: Record<string, number> = {}
beforeEach(() => {
  setHeldDocsFirstReadMsForTests(0)
  localStorage.clear()
  h.fetch.mockReset()
  h.fetch.mockResolvedValue({ revision: 1, docs: [] })
  useProjectsStore.setState({ projects: [{ id: 'p1', path: '/ws', name: 'ws', workspaces: [] }] as never })
  useTabsStore.setState({ tabs: [termTab('a')], activeTabId: 'a', splitCount: 2, extraGroups: [{ tabs: [termTab('b')], activeTabId: 'b' }], activeGroupIndex: 0 })
  counts = {}
  setPerfCountSink((name, n) => {
    counts[name] = (counts[name] ?? 0) + n
  })
})
afterEach(() => {
  setPerfCountSink(null)
  cleanup()
  resetHeldDocsFeedForTests()
  useTabsStore.setState({ tabs: [], activeTabId: null, splitCount: 1, extraGroups: [], activeGroupIndex: 0 })
})

describe('the held-docs button in the tab bar', () => {
  it('guard: only on the rightmost column\'s bar, right of split and before Remove column', async () => {
    renderInPrimaryRoom(
      <>
        <div data-col="0"><TabBar cwd="/ws" groupIndex={0} /></div>
        <div data-col="1"><TabBar cwd="/ws" groupIndex={1} /></div>
      </>,
    )
    await flush()
    const buttons = document.querySelectorAll('[data-held-docs-button]')
    expect(buttons).toHaveLength(1)
    const btn = buttons[0]
    expect(btn.closest('[data-col]')?.getAttribute('data-col')).toBe('1')
    expect(btn.previousElementSibling).toBe(screen.getByLabelText('Split into columns'))
    expect(btn.nextElementSibling).toBe(screen.getByLabelText('Remove column'))
    // One feed for the workspace, whatever the number of bars.
    expect(h.fetch).toHaveBeenCalledTimes(1)
    expect(h.fetch).toHaveBeenCalledWith(primaryScope(), 'p1')
  })

  it('guard: a feed change redraws the button, never the tab bar', async () => {
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={1} />)
    await flush()
    counts = {}
    const key = heldDocsKey(primaryScope(), 'p1')
    for (let i = 1; i <= 5; i++) {
      act(() => {
        useHeldDocsFeed.setState((s) => ({
          entries: { ...s.entries, [key]: { status: 'ready', snap: { revision: 1 + i, docs: Array.from({ length: i }, (_, n) => ({ path: `d${n}.md`, hasTab: false, agents: [] })) } } },
        }))
      })
    }
    expect(document.querySelector('[data-held-docs-button]')?.getAttribute('data-count')).toBe('5')
    expect(counts['tabbar.render'] ?? 0).toBe(0)
  })
})
