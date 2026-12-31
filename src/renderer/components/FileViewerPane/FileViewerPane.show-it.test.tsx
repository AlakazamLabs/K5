// @vitest-environment jsdom
// "Show it" shows the text that was never saved, with the real text editor: also
// in a file that opens in a preview, which may draw the file as it is saved.

import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import { afterEach, beforeAll, beforeEach, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react'
import { EditorView } from '@codemirror/view'

const daemonCliGet = vi.hoisted(() => vi.fn())
vi.mock('@/lib/daemon-cli', async (orig) => ({ ...(await orig<typeof import('@/lib/daemon-cli')>()), daemonCliGet, daemonCliPost: vi.fn(async () => ({ success: true })) }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
// The previews draw what they are handed: a page the file as saved, the rest the text.
vi.mock('./FilePreview', async (orig) => ({
  ...(await orig<typeof import('./FilePreview')>()),
  FilePreview: (p: { category: string; text: string; saved: string }) => <div data-testid="preview">{p.category === 'html' ? p.saved : p.text}</div>,
}))

import { setEditorPreview } from '@/lib/editor/preview-switch'
import { OWN_DRAFTS, putDraft, resetDraftsForTests } from '@/lib/editor/save-model/drafts'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { FileViewerPane } from './FileViewerPane'

// The simulated page measures no text; the editor asks where a line is before it scrolls to it.
Range.prototype.getClientRects ??= () => Object.assign([], { item: () => null }) as unknown as DOMRectList

const DISK = Array.from({ length: 300 }, (_, i) => `line ${i}`).join('\n') + '\n'
const AT = DISK.length
const MINE = `${DISK}never saved\n`
const pause = (ms: number): Promise<void> => act(async () => void (await new Promise((r) => setTimeout(r, ms))))
const view = (): EditorView | null => {
  const dom = document.querySelector<HTMLElement>('.cm-editor')
  return dom && EditorView.findFromDOM(dom)
}

beforeAll(async () => {
  await import('./CodeEditor')
  await import('@/components/Editor/EditorFile')
}, 60_000)
beforeEach(() => {
  globalThis.indexedDB = new IDBFactory()
  resetDraftsForTests()
  daemonCliGet.mockImplementation(async (_scope: unknown, route: string, q: { path: string }) => {
    if (route === 'fs/read-file') return { path: q.path, content: DISK }
    throw new Error(`unexpected GET ${route}`)
  })
})
afterEach(() => {
  cleanup()
  window.localStorage.clear()
  vi.restoreAllMocks()
})
const open = (path: string): void => void renderInPrimaryRoom(<FileViewerPane filePath={path} paneId="p" tabId="t" />)

it.each(['md', 'html', 'csv', 'mmd', 'puml', 'dxf', 'txt'])('.%s: the text is in the editor, the cursor where it begins to differ, and the keyboard in it', async (ext) => {
  const file = `/ws/notes.${ext}`
  await putDraft(OWN_DRAFTS, file, MINE, DISK)
  open(file)
  const press = await screen.findByRole('button', { name: 'Show it' })
  if (ext !== 'txt') expect(view(), 'it opens in its preview').toBeNull()
  fireEvent.click(press)
  await waitFor(() => expect(view()?.state.doc.toString()).toBe(MINE))
  await waitFor(() => expect(view()?.state.selection.main.head).toBe(AT))
  expect(view()?.hasFocus).toBe(true)
})

it('the person’s own choice after that stands: Preview, and Edit again, move nothing', async () => {
  await putDraft(OWN_DRAFTS, '/ws/notes.md', MINE, DISK)
  open('/ws/notes.md')
  fireEvent.click(await screen.findByRole('button', { name: 'Show it' }))
  await waitFor(() => expect(view()?.state.selection.main.head).toBe(AT))
  fireEvent.click(screen.getByRole('button', { name: 'Preview' }))
  await pause(30)
  expect(view()).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'Edit' }))
  await waitFor(() => expect(view()?.state.doc.toString()).toBe(MINE))
  await pause(50)
  expect(view()?.hasFocus).toBe(false)
})

it.each(['html', 'csv', 'mmd'])('the new editor, .%s: it brings the text back by itself, and shows it', async (ext) => {
  setEditorPreview('code', true)
  await putDraft(OWN_DRAFTS, `/ws/notes.${ext}`, MINE, DISK)
  open(`/ws/notes.${ext}`)
  await screen.findByText(/^Restored your unsaved changes/)
  await waitFor(() => expect(view()?.state.doc.toString()).toBe(MINE))
})

it('guard: the new editor, nothing to bring back: a file with a preview opens in it', async () => {
  setEditorPreview('code', true)
  open('/ws/notes.csv')
  await screen.findByTestId('preview')
  await pause(50)
  expect(view()).toBeNull()
})
