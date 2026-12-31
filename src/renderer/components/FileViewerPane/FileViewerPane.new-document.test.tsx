// @vitest-environment jsdom
//
// A new document (a tab that isn't a file yet) in the new editors: a first
// save that fails says so, as every other save does, and the text stays
// unsaved.

import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, screen } from '@testing-library/react'
import { DaemonHttpError } from '@/lib/daemon-http-error'

const post = vi.hoisted(() => vi.fn())
vi.mock('@/lib/daemon-cli', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(async (_s: unknown, route: string) => {
    if (route === 'fs/read-file') throw new DaemonHttpError('File not found', 400, 'not_found', null, { error: 'File not found', code: 'not_found' })
    return {}
  }),
  daemonCliPost: (...a: unknown[]) => post(...a),
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('./CodeEditor', () => ({
  getLanguageName: () => 'Text',
  CodeEditor: (p: { code: string; onChange?: (c: string) => void; onSave?: (c: string) => void }) => (
    <textarea data-testid="fake-editor" value={p.code} onChange={(e) => p.onChange?.(e.target.value)} onKeyDown={(e) => void (e.key === 's' && e.metaKey && p.onSave?.(e.currentTarget.value))} />
  ),
}))

import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { getDraft, OWN_DRAFTS, resetDraftsForTests } from '@/lib/editor/save-model/drafts'
import { setEditorPreview, type EditorKind } from '@/lib/editor/preview-switch'
import { useTabsStore, type Item, type PaneGroup, type Tab } from '@/stores/tabs'
import { useToastStore } from '@/stores/toast'
import { FileViewerPane } from './FileViewerPane'

const settle = (ms = 60): Promise<void> => act(() => new Promise<void>((r) => setTimeout(r, ms)))
let refuse: Error | null
let made: string[]

const open = async (path: string): Promise<() => void> => {
  const item: Item = { id: 'p', type: 'file-viewer', data: { filePath: path }, pinned: false }
  const pg: PaneGroup = { id: 'pg', items: [item], activeItemIndex: 0 }
  const tab: Tab = { id: 't', title: path.split('/').pop()!, mosaicTree: pg.id, paneGroups: new Map([[pg.id, pg]]) }
  useTabsStore.setState({ tabs: [tab], activeTabId: 't', splitCount: 1, extraGroups: [], activeGroupIndex: 0 })
  const view = renderInPrimaryRoom(<FileViewerPane filePath={path} paneId="p" paneGroupId="pg" tabId="t" />)
  await screen.findByTestId('editor-file')
  const source = screen.queryByRole('button', { name: 'Source' }) ?? screen.queryByRole('tab', { name: 'Source' }) ?? screen.queryByRole('radio', { name: 'Source' })
  if (!screen.queryByTestId('fake-editor') && source) fireEvent.click(source)
  await screen.findByTestId('fake-editor')
  return view.unmount
}
const type = (text: string): boolean => fireEvent.change(screen.getByTestId('fake-editor'), { target: { value: text } })
const cmdS = async (): Promise<void> => {
  fireEvent.keyDown(screen.getByTestId('fake-editor'), { key: 's', metaKey: true })
  await settle()
}
const bar = (): string => screen.queryByTestId('ed-save-notice')?.textContent ?? ''
const unsaved = (): boolean => screen.getByTestId('editor-file').hasAttribute('data-dirty')
const asks = (): boolean => useTabsStore.getState().dirtyTabIdsForProject('p').includes('t')

for (const [kind, file] of [['code', '/ws/Untitled.txt'], ['markdown', '/ws/Untitled.md']] as Array<[EditorKind, string]>)
  describe(`a new document in the ${kind} editor`, () => {
    const name = file.split('/').pop()!
    beforeEach(() => {
      globalThis.indexedDB = new IDBFactory()
      resetDraftsForTests()
      useToastStore.setState({ toasts: [] })
      setEditorPreview(kind, true)
      refuse = new DaemonHttpError('Permission denied (os error 13)', 400, null)
      made = []
      post.mockReset()
      post.mockImplementation(async (_s: unknown, route: string, body: { dir: string; prefer: string; content: string }) => {
        if (route !== 'fs/create-untitled') return {}
        if (refuse) throw refuse
        made.push(body.content)
        return { path: `${body.dir}/${body.prefer}`, name: body.prefer }
      })
    })
    afterEach(async () => {
      refuse = null
      cleanup()
      setEditorPreview(kind, false)
      await settle()
    })

    it('guard: the first save fails: the bar says so and the text stays unsaved; the next one makes the file', async () => {
      await open(file)
      type('mine\n')
      await cmdS()
      expect(bar()).toContain(`Couldn’t save ${name}`)
      expect([unsaved(), asks()]).toEqual([true, true])
      refuse = null
      await cmdS()
      expect(made).toEqual(['mine\n'])
      expect([bar(), unsaved(), asks()]).toEqual(['', false, false])
    })

    it('after a failed first save the closed tab tries once more, and keeps the text when that fails too', async () => {
      const close = await open(file)
      type('mine\n')
      await cmdS()
      expect(await getDraft(OWN_DRAFTS, file)).toBeNull()
      close()
      await settle()
      expect((await getDraft(OWN_DRAFTS, file))?.text).toBe('mine\n')
      expect(useToastStore.getState().toasts.map((t) => t.message).join()).toContain(name)
    })
  })
