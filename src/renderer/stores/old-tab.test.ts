import { describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))

import { needsNewTab, reopenAsNewKind } from './old-tab'
import { useTabsStore, type Item, type Tab } from './tabs'

const terminal = (id: string): Item => ({ id, type: 'terminal', data: { terminalId: `t-${id}`, cwd: '/ws', command: 'claude', args: ['--resume', 'c1'] } })
const tab = (id: string, items: Item[]): Tab => ({ id, title: id, mosaicTree: `pg-${id}`, paneGroups: new Map([[`pg-${id}`, { id: `pg-${id}`, items, activeItemIndex: 0 }]]) })

describe('a saved tab of the older kind in a fenced workspace', () => {
  it('goes on as the current kind in its place, and no other tab changes', () => {
    const other = tab('other', [terminal('x')])
    useTabsStore.setState({
      tabs: [other, tab('one', [terminal('a'), terminal('b')])],
      extraGroups: [{ tabs: [tab('two', [terminal('c')])], activeTabId: 'two' }],
    })
    reopenAsNewKind(useTabsStore, 'b')
    reopenAsNewKind(useTabsStore, 'c')
    const s = useTabsStore.getState()
    const data = (t: Tab): unknown[] => [...t.paneGroups.values()].flatMap((g) => g.items.map((i) => i.data))
    const old = (id: string) => terminal(id).data
    expect(s.tabs[0]).toBe(other)
    expect(data(s.tabs[1])).toEqual([old('a'), { ...old('b'), renderer: 'kessel' }])
    expect(data(s.extraGroups[0].tabs[0])).toEqual([{ ...old('c'), renderer: 'kessel' }])
  })

  it('only for that refusal', () => {
    expect(needsNewTab(Object.assign(new Error('fence'), { code: 'fence_needs_new_tab' }))).toBe(true)
    for (const e of [new Error('fence_needs_new_tab'), { code: 'other' }, null, undefined]) expect(needsNewTab(e)).toBe(false)
  })
})
