// Desktop mode's dock model: one app per kind in a fixed order, counts of
// open, minimised and background windows (a tab with no layout entry waits
// in the background), and drawer apps only once they have an entry.

import { describe, expect, it } from 'vitest'
import type { Tab } from '@/stores/tabs-types'
import { allDesktopTabs, appBarModel, dockModel, desktopKindOfTab } from './dock-model'
import { emptyDesktopState, type DesktopState } from './types'

function tab(id: string, type: string | null, extra: Partial<Tab> = {}, data: object = {}): Tab {
  const items = type ? [{ id: `${id}-i`, type, data }] : []
  return {
    id,
    title: id,
    mosaicTree: 'pg',
    paneGroups: new Map([['pg', { id: 'pg', items, activeItemIndex: 0 }]]),
    ...extra,
  } as unknown as Tab
}

const file = (id: string, filePath: string): Tab => tab(id, 'file-viewer', {}, { filePath })

describe('dock model', () => {
  it('kinds: Chat, then what the first pane shows', () => {
    expect(desktopKindOfTab(tab('c', 'terminal', { isSystemAgent: true }))).toBe('chat')
    expect(desktopKindOfTab(tab('a', 'agent'))).toBe('chat')
    expect(desktopKindOfTab(tab('t', 'terminal'))).toBe('terminal')
    expect(desktopKindOfTab(tab('b', 'browser'))).toBe('browser')
    expect(desktopKindOfTab(tab('f', 'file-viewer'))).toBe('file')
    expect(desktopKindOfTab(tab('g', 'changes'))).toBe('changes')
    expect(desktopKindOfTab(tab('d', 'design'))).toBe('design')
    expect(desktopKindOfTab(tab('m', 'mobile'))).toBe('mobile')
    expect(desktopKindOfTab(tab('r', 'desktop'))).toBe('remote-desktop')
    expect(desktopKindOfTab(tab('e', null))).toBe('terminal')
  })

  it('guard: a file is its type\'s app, by its name; renamed to another type it moves there; any other file is the Editor\'s', () => {
    expect(desktopKindOfTab(file('a', '/ws/Q1 review.pptx'))).toBe('doc:pptx')
    expect(desktopKindOfTab(file('a', '/ws/pier.DXF'))).toBe('doc:dxf')
    expect(desktopKindOfTab(file('a', '/ws/pier.md'))).toBe('doc:markdown')
    expect(desktopKindOfTab(file('a', '/ws/photo.png'))).toBe('file')
  })

  it('guard: two windows of different types are two apps, in the order of the + menu, where files stand', () => {
    const tabs = [tab('d', 'design'), tab('g', 'changes'), file('x', 'x.png'), file('s', 's.pptx'), file('s2', 't.pptx'), file('m', 'm.md'), tab('b', 'browser')]
    expect(dockModel(tabs, emptyDesktopState()).map((a) => [a.kind, a.windows.length])).toEqual([
      ['browser', 1],
      ['doc:markdown', 1],
      ['doc:pptx', 2],
      ['file', 1],
      ['changes', 1],
      ['design', 1],
    ])
  })

  it('guard: a tab with no entry is in the background; counts per app', () => {
    const state: DesktopState = {
      ...emptyDesktopState(),
      windows: { chat: { r: [0, 0, 0.5, 0.5] }, t1: { r: [0, 0, 0.5, 0.5], min: true }, 'app:files': { r: [0.5, 0, 0.5, 1] } },
    }
    const apps = dockModel([tab('t2', 'terminal'), tab('chat', 'terminal', { isSystemAgent: true }), tab('t1', 'terminal'), tab('b1', 'browser')], state)
    expect(apps.map((a) => a.kind)).toEqual(['chat', 'terminal', 'browser', 'files'])
    const term = apps.find((a) => a.kind === 'terminal')!
    expect([term.open, term.minimised, term.background]).toEqual([0, 1, 1])
    expect(term.windows.map((w) => [w.id, w.placed, w.minimised])).toEqual([
      ['t2', false, false],
      ['t1', true, true],
    ])
    expect(apps.find((a) => a.kind === 'browser')!.background).toBe(1)
    expect(apps.find((a) => a.kind === 'files')!.open).toBe(1)
  })

  it('guard: pinned apps stand left in the order pinned, with or without a window; every other with a window, open, minimised or waiting, right', () => {
    const state: DesktopState = { ...emptyDesktopState(), windows: { s: { r: [0, 0, 0.5, 0.5] }, d: { r: [0, 0, 0.5, 0.5], min: true } } }
    const sides = (tabs: Tab[], pins: Parameters<typeof appBarModel>[1]): unknown => {
      const bar = appBarModel(dockModel(tabs, state), pins)
      return [bar.pinned.map((a) => `${a.kind} ${a.windows.length}`), bar.temporary.map((a) => a.kind)]
    }
    const tabs = [file('s', 's.pptx'), file('d', 'd.dxf'), tab('m', 'mobile'), tab('t', 'terminal')]
    expect(sides(tabs, ['files', 'terminal'])).toEqual([['files 0', 'terminal 1'], ['doc:dxf', 'doc:pptx', 'mobile']])
    // The last window closed: a temporary one goes, a pinned one stays.
    expect(sides([], ['files', 'terminal'])).toEqual([['files 0', 'terminal 0'], []])
    expect(sides(tabs, [])).toEqual([[], ['terminal', 'doc:dxf', 'doc:pptx', 'mobile']])
  })

  it('no drawer app without an entry; an empty room has an empty dock', () => {
    expect(dockModel([], emptyDesktopState())).toEqual([])
  })

  it('guard: every column\'s tabs are windows, each once', () => {
    const main = [tab('chat', 'terminal', { isSystemAgent: true }), tab('t1', 'terminal')]
    const extra = [{ tabs: [tab('b1', 'browser')] }, { tabs: [tab('f1', 'file-viewer'), tab('t1', 'terminal')] }]
    expect(allDesktopTabs(main, extra).map((t) => t.id)).toEqual(['chat', 't1', 'b1', 'f1'])
    expect(allDesktopTabs(main).map((t) => t.id)).toEqual(['chat', 't1'])
    const kinds = dockModel(allDesktopTabs(main, extra), emptyDesktopState()).map((a) => a.kind)
    expect(kinds).toEqual(['chat', 'terminal', 'browser', 'file'])
  })

  it('guard: a tab named like a prototype property is still in the background', () => {
    const apps = dockModel([tab('toString', 'terminal'), tab('constructor', 'terminal')], emptyDesktopState())
    expect(apps[0].background).toBe(2)
    expect(apps[0].windows.every((w) => !w.placed && !w.minimised)).toBe(true)
  })
})
