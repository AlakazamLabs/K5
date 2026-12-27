// @vitest-environment jsdom
//
// A file opened from a terminal goes into the viewer beside it. A viewer with
// unsaved text keeps its file: the other one gets a tab of its own there
// (lib/unsaved-viewers.ts).

import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, screen } from '@testing-library/react'

const daemonCliGet = vi.hoisted(() => vi.fn())
const daemonCliPost = vi.hoisted(() => vi.fn())
vi.mock('@/lib/daemon-cli', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/daemon-cli')>()
  return { ...actual, daemonCliGet: (...a: unknown[]) => daemonCliGet(...a), daemonCliPost: (...a: unknown[]) => daemonCliPost(...a) }
})
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/components/DiffViewer/DiffViewer', () => ({ DiffViewer: (p: { filePath: string }) => <div data-testid={`diff ${p.filePath}`} /> }))
vi.mock('./CodeEditor', () => ({
  getLanguageName: () => 'Plain Text',
  CodeEditor: (p: { code: string; filePath: string; onChange?: (c: string) => void }) => (
    <textarea data-testid={`editor ${p.filePath}`} value={p.code} onChange={(e) => p.onChange?.(e.target.value)} />
  ),
}))

import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { useTabsStore, type FileViewerItemData, type Item, type PaneGroup, type Tab } from '@/stores/tabs'
import { FileViewerPane } from './FileViewerPane'

const disk: Record<string, string> = { '/ws/a.txt': 'a\n', '/ws/b.txt': 'b\n', '/ws/c.txt': 'c\n' }
const settle = (): Promise<void> => act(() => new Promise<void>((r) => setTimeout(r, 40)))

/** The pane beside the terminal, drawn from the store as the app draws it. */
function Beside(): React.JSX.Element {
  const items = useTabsStore((s) => s.tabs.find((t) => t.id === 't')?.paneGroups.get('beside')?.items) ?? []
  return (
    <>
      {items.map((i) => (
        <FileViewerPane key={i.id} filePath={(i.data as FileViewerItemData).filePath} mode={(i.data as FileViewerItemData).mode} paneId={i.id} paneGroupId="beside" tabId="t" />
      ))}
    </>
  )
}
const files = (): string[] => useTabsStore.getState().tabs[0].paneGroups.get('beside')!.items.map((i) => (i.data as FileViewerItemData).filePath)
const editor = (file: string): HTMLTextAreaElement => screen.getByTestId(`editor ${file}`) as HTMLTextAreaElement
const link = async (file: string): Promise<void> => {
  act(() => useTabsStore.getState().openFileInPaneGroup('t', 'beside', file))
  await settle()
}
const type = async (file: string, text: string): Promise<void> => {
  fireEvent.change(editor(file), { target: { value: text } })
  await settle()
}

beforeEach(async () => {
  daemonCliGet.mockImplementation(async (_s: unknown, route: string, q: { path: string }) => {
    if (route !== 'fs/read-file') throw new Error(route)
    return { content: disk[q.path] }
  })
  daemonCliPost.mockReset()
  daemonCliPost.mockResolvedValue({})
  const item: Item = { id: 'first', type: 'file-viewer', data: { filePath: '/ws/a.txt' }, pinned: false }
  const pg: PaneGroup = { id: 'beside', items: [item], activeItemIndex: 0 }
  const tab: Tab = { id: 't', title: 't', mosaicTree: pg.id, paneGroups: new Map([[pg.id, pg]]) }
  useTabsStore.setState({ tabs: [tab], activeTabId: 't', splitCount: 1, extraGroups: [], activeGroupIndex: 0 })
  renderInPrimaryRoom(<Beside />)
  await screen.findByTestId('editor /ws/a.txt')
  await settle()
})
afterEach(async () => {
  cleanup()
  await settle()
})

describe('a file opened from a terminal, beside a viewer', () => {
  it('guard: nothing unsaved: it takes the viewer’s place, as before', async () => {
    await link('/ws/b.txt')
    expect(files()).toEqual(['/ws/b.txt'])
    expect(editor('/ws/b.txt').value).toBe('b\n')
  })

  it('guard: unsaved text keeps its viewer; the file gets its own, and so does the next one', async () => {
    await type('/ws/a.txt', 'a\nmine\n')
    await link('/ws/b.txt')
    expect(files()).toEqual(['/ws/a.txt', '/ws/b.txt'])
    expect([editor('/ws/a.txt').value, editor('/ws/b.txt').value]).toEqual(['a\nmine\n', 'b\n'])
    // The second viewer has nothing unsaved: it is the one that is taken now.
    await link('/ws/c.txt')
    expect(files()).toEqual(['/ws/a.txt', '/ws/c.txt'])
    expect(editor('/ws/a.txt').value).toBe('a\nmine\n')
    // And the tab says there is unsaved text in it.
    expect(useTabsStore.getState().tabs[0].isDirty).toBe(true)
  })

  it('guard: the same file again: its own viewer comes forward, with its text', async () => {
    await type('/ws/a.txt', 'a\nmine\n')
    await link('/ws/b.txt')
    await link('/ws/a.txt')
    expect(files()).toEqual(['/ws/a.txt', '/ws/b.txt'])
    expect(useTabsStore.getState().tabs[0].paneGroups.get('beside')!.activeItemIndex).toBe(0)
    expect(editor('/ws/a.txt').value).toBe('a\nmine\n')
  })

  it('guard: typed back to the file’s text: nothing unsaved, and the other file shows its own text', async () => {
    await type('/ws/a.txt', 'a\nmine\n')
    await type('/ws/a.txt', 'a\n')
    await link('/ws/b.txt')
    expect(editor('/ws/b.txt').value).toBe('b\n')
    expect(useTabsStore.getState().tabs[0].isDirty ?? false).toBe(false)
  })
})

describe('a tab’s unsaved mark', () => {
  const marked = (): boolean => !!useTabsStore.getState().tabs.find((t) => t.id === 't')?.isDirty
  /** A viewer closed on its own; the tab stays. */
  const closeViewer = async (file: string): Promise<void> => {
    act(() =>
      useTabsStore.setState((s) => ({
        tabs: s.tabs.map((t) => {
          const pg = t.paneGroups.get('beside')!
          return { ...t, paneGroups: new Map([['beside', { ...pg, items: pg.items.filter((i) => (i.data as FileViewerItemData).filePath !== file), activeItemIndex: 0 }]]) }
        }),
      })),
    )
    await settle()
  }

  it('guard: the viewer with unsaved text closes, a clean one stays: the mark goes', async () => {
    await type('/ws/a.txt', 'a\nmine\n')
    await link('/ws/b.txt')
    expect(marked()).toBe(true)
    await closeViewer('/ws/a.txt')
    expect(files()).toEqual(['/ws/b.txt'])
    expect(marked()).toBe(false)
  })

  it('guard: two have unsaved text and one closes: the mark stays, until the other is done too', async () => {
    await type('/ws/a.txt', 'a\nmine\n')
    await link('/ws/b.txt')
    await type('/ws/b.txt', 'b\nmine\n')
    await closeViewer('/ws/a.txt')
    expect(marked()).toBe(true)
    await closeViewer('/ws/b.txt')
    expect(marked()).toBe(false)
  })

  it('guard: a clean viewer closing leaves a mark that isn’t its own alone (a new document, not saved yet)', async () => {
    act(() => useTabsStore.getState().setTabDirty('t', true))
    await closeViewer('/ws/a.txt')
    expect(marked()).toBe(true)
  })

  it('guard: the workspace is switched and shown again: the tab put aside keeps what the leave question read, nothing else is touched, and back it says what is so', async () => {
    await type('/ws/a.txt', 'a\nmine\n')
    expect(useTabsStore.getState().dirtyTabIdsForProject('any')).toEqual(['t'])
    const aside = useTabsStore.getState().tabs
    const other: Tab = { id: 'other', title: 'other', mosaicTree: null, paneGroups: new Map(), isDirty: true }
    act(() => useTabsStore.setState({ tabs: [other], activeTabId: 'other' }))
    await settle()
    expect([aside[0].isDirty, useTabsStore.getState().tabs]).toEqual([true, [other]])
    act(() => useTabsStore.setState({ tabs: aside, activeTabId: 't' }))
    await settle()
    expect(marked()).toBe(false)
  })
})

describe('changes opened from a list, beside a viewer', () => {
  it('guard: they take a clean viewer’s place, as before', async () => {
    act(() => useTabsStore.getState().openDiffInPane('t', '/ws/b.txt'))
    await settle()
    expect(files()).toEqual(['/ws/b.txt'])
    expect(screen.getByTestId('diff /ws/b.txt')).toBeTruthy()
  })

  for (const file of ['/ws/b.txt', '/ws/a.txt'])
    it(`guard: unsaved text keeps its viewer, also for the changes of ${file === '/ws/a.txt' ? 'the same file' : 'another file'}`, async () => {
      await type('/ws/a.txt', 'a\nmine\n')
      act(() => useTabsStore.getState().openDiffInPane('t', file))
      await settle()
      expect(files()).toEqual(['/ws/a.txt', file])
      expect(editor('/ws/a.txt').value).toBe('a\nmine\n')
      expect(screen.getByTestId(`diff ${file}`)).toBeTruthy()
      expect(daemonCliPost).not.toHaveBeenCalled()
    })
})
