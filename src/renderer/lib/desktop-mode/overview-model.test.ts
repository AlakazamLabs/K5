// Desktop mode's Overview, pure: which workspaces are desktops, where each
// window sits in the thumbnail (its slot when snapped), what is left out
// (minimised, waiting in the background, closed), and a fixed order.

import { describe, expect, it } from 'vitest'
import { overviewDesktops, overviewTabOfSaved, overviewWindows, SLOT_RECTS, type OverviewTab } from './overview-model'
import { emptyDesktopState, type DesktopState } from './types'
import type { ProjectWithWorkspaces } from '@/stores/projects'

const ws = (id: string, name: string) => ({ id, name, branch: null }) as unknown as ProjectWithWorkspaces['workspaces'][number]
const project = (id: string, on: number, workspaces = [ws(`w-${id}`, 'main')]) =>
  ({ id, name: id, desktopMode: on, workspaces }) as unknown as ProjectWithWorkspaces

describe('which workspaces are desktops', () => {
  it('guard: only workspaces whose Desktop mode is on, in the sidebar\'s order; the workspace named only when there are several', () => {
    const list = overviewDesktops([project('website', 1), project('docs', 0), project('atlas', 1, [ws('w-1', 'main'), ws('w-2', 'redesign')])])
    expect(list.map((d) => d.layoutKey)).toEqual(['website:w-website', 'atlas:w-1', 'atlas:w-2'])
    expect(list[0].workspace).toBeNull()
    expect(list[2].workspace).toBe('redesign')
  })
})

describe('the thumbnail\'s windows', () => {
  const tabs: OverviewTab[] = [
    { id: 'b', title: 'build', kind: 'terminal' },
    { id: 'a', title: 'docs', kind: 'browser' },
    { id: 'c', title: 'tests', kind: 'terminal' },
    { id: 'd', title: 'notes', kind: 'file' },
  ]
  const state: DesktopState = {
    ...emptyDesktopState(),
    windows: {
      b: { r: [0.1, 0.1, 0.4, 0.4] },
      a: { r: [0.2, 0.2, 0.3, 0.3], slot: 'r' },
      c: { r: [0, 0, 0.5, 0.5], min: true },
      gone: { r: [0, 0, 0.5, 0.5] },
      'app:files': { r: [0.6, 0.6, 0.3, 0.3] },
    },
  }

  it('guard: a snapped window sits in its slot; minimised, background and closed windows are left out', () => {
    const w = overviewWindows(state, tabs)
    expect(w.map((x) => x.id)).toEqual(['a', 'app:files', 'b'])
    expect(w[0].r).toEqual(SLOT_RECTS.r)
    expect(w[1]).toMatchObject({ kind: 'files', title: '' })
    expect(w[2]).toMatchObject({ kind: 'terminal', title: 'build', r: [0.1, 0.1, 0.4, 0.4] })
  })

  it('guard: drawn in this client\'s stacking when it has one (bottom first), else by id; never from the shared layout', () => {
    expect(overviewWindows(state, tabs, ['b', 'a']).map((x) => x.id)).toEqual(['app:files', 'b', 'a'])
    expect(overviewWindows({ ...emptyDesktopState(), windows: { b: state.windows.b, a: state.windows.a } }, tabs).map((x) => x.id)).toEqual(['a', 'b'])
  })

  it('a saved tab\'s kind reads its plain pane groups', () => {
    const saved = { id: 'x', title: 'site', mosaicTree: null, paneGroups: { g: { id: 'g', items: [{ type: 'browser', data: {} }], activeItemIndex: 0 } } }
    expect(overviewTabOfSaved(saved as never)).toEqual({ id: 'x', title: 'site', kind: 'browser' })
  })

  it('guard: a file\'s type shows in the Overview as in the bar, live or saved', () => {
    const saved = { id: 'x', title: 'Q1', mosaicTree: null, paneGroups: { g: { id: 'g', items: [{ type: 'file-viewer', filePath: '/ws/Q1.pptx' }], activeItemIndex: 0 } } }
    expect(overviewTabOfSaved(saved as never).kind).toBe('doc:pptx')
  })

  it('an empty desktop draws nothing', () => {
    expect(overviewWindows(emptyDesktopState(), tabs)).toEqual([])
  })
})
