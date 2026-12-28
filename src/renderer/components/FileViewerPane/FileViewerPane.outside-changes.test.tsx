// @vitest-environment jsdom
//
// A file nobody edits here follows each change made outside, with the real
// text editor; leaving it writes nothing.

import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import { createHash } from 'node:crypto'
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, waitFor } from '@testing-library/react'
import { EditorView } from '@codemirror/view'

const daemonCliGet = vi.hoisted(() => vi.fn())
const daemonCliPost = vi.hoisted(() => vi.fn())
vi.mock('@/lib/daemon-cli', async (orig) => ({ ...(await orig<typeof import('@/lib/daemon-cli')>()), daemonCliGet, daemonCliPost }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@shared/constants', async (orig) => ({ ...(await orig<object>()), FILE_POLL_INTERVAL: 40 }))

import { DaemonHttpError } from '@/lib/daemon-http-error'
import { setEditorPreview } from '@/lib/editor/preview-switch'
import { resetDraftsForTests } from '@/lib/editor/save-model/drafts'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { useWindowFocusStore } from '@/stores/window-focus'
import { FileViewerPane } from './FileViewerPane'

const pause = (ms: number): Promise<void> => act(async () => void (await new Promise((r) => setTimeout(r, ms))))
const sha = (text: string): string => createHash('sha256').update(text).digest('hex')
/** The file on the server's disk. */
let disk = ''
/** Each test has a file of its own: a draft or a late save of another test's is not this one's. */
let file = ''
let files = 0
const writes = (): { content: string; expect: string }[] =>
  daemonCliPost.mock.calls.filter((c) => c[1] === 'fs/write-file' && (c[2] as { path: string }).path === file).map((c) => c[2] as { content: string; expect: string })
/** Set: the next read is answered when this is. */
let hold: Promise<void> | null = null
let asked = 0
const saveKey = (view: EditorView): void => {
  for (const mod of [{ metaKey: true }, { ctrlKey: true }]) fireEvent.keyDown(view.contentDOM, { key: 's', code: 'KeyS', keyCode: 83, ...mod })
}

beforeAll(async () => {
  await import('./CodeEditor')
  await import('@/components/Editor/EditorFile')
}, 60_000)
beforeEach(() => {
  globalThis.indexedDB = new IDBFactory()
  resetDraftsForTests()
  // What is saved is on the disk from then on, if the file was the one it names.
  daemonCliPost.mockReset().mockImplementation(async (_scope: unknown, route: string, b: { path: string; content: string; expect?: string }) => {
    if (route !== 'fs/write-file' || b.path !== file) return { success: true }
    if (b.expect !== sha(disk)) throw new DaemonHttpError('changed', 409, 'file_changed', null, { code: 'file_changed', current: { sha256: sha(disk), content: disk } })
    disk = b.content
    return { success: true }
  })
  hold = null
  daemonCliGet.mockImplementation(async (_scope: unknown, route: string, q: { path: string }) => {
    if (route === 'fs/read-file') {
      asked++
      await hold
      return { path: q.path, content: disk }
    }
    throw new Error(`unexpected GET ${route}`)
  })
  useWindowFocusStore.setState({ isFocused: true } as never)
})
afterEach(() => {
  cleanup()
  window.localStorage.clear()
})

describe.each([
  ["today's editor", false],
  ['the new editor', true],
])('a file open and unchanged here (%s)', (_name, preview) => {
  const open = async (): Promise<{ view: () => EditorView; text: () => string; leave: () => Promise<unknown[]>; words: () => string }> => {
    if (preview) setEditorPreview('code', true)
    file = `/w/notes-${++files}.ts`
    disk = 'the first words\n'
    const r = renderInPrimaryRoom(<FileViewerPane filePath={file} paneId="p1" tabId="t1" />)
    const view = (): EditorView => EditorView.findFromDOM(r.container.querySelector<HTMLElement>('.cm-editor')!)!
    const text = (): string => (r.container.querySelector('.cm-editor') ? view().state.doc.toString() : '')
    await waitFor(() => expect(text()).toBe(disk), { timeout: 5000 })
    return {
      view,
      text,
      words: () => r.container.textContent ?? '',
      leave: async () => {
        r.unmount()
        await pause(200)
        return writes()
      },
    }
  }

  it('each of several outside changes is shown, and leaving writes nothing', async () => {
    const f = await open()
    for (const next of ['the second words\n', 'the third words\n', 'the fourth words\n']) {
      disk = next
      await waitFor(() => expect(f.text()).toBe(next), { timeout: 3000 })
    }
    expect(f.words()).not.toContain('Modified')
    expect(await f.leave()).toEqual([])
  })

  it('words typed and taken back are no edit: the next outside change is shown', async () => {
    const f = await open()
    act(() => f.view().dispatch({ changes: { from: 0, insert: 'x' } }))
    act(() => f.view().dispatch({ changes: { from: 0, to: 1 } }))
    disk = 'the second words\n'
    await waitFor(() => expect(f.text()).toBe(disk), { timeout: 3000 })
    expect(await f.leave()).toEqual([])
  })

  it('waiting and ⌘S after two outside changes write nothing', async () => {
    const f = await open()
    disk = 'the second words\n'
    await pause(300)
    disk = 'the third words\n'
    await pause(1500)
    saveKey(f.view())
    await pause(200)
    expect(await f.leave()).toEqual([])
  })

  // The answer comes `steps` turns before the typed words; at one of them it
  // is taken in after the typing and before the window has drawn it.
  it.each([0, 1, 2, 3, 4, 5, 6, 7, 8])('typing starts while a read is on its way (%i): no save writes over the change', async (steps) => {
    const f = await open()
    let answer = (): void => undefined
    hold = new Promise((r) => (answer = r))
    const before = asked
    await waitFor(() => expect(asked).toBeGreaterThan(before))
    disk = 'the second words\n'
    answer()
    for (let i = 0; i < steps; i++) await Promise.resolve()
    const read = f.text()
    f.view().dispatch({ changes: { from: 0, insert: 'mine, ' } })
    await pause(300)
    saveKey(f.view())
    await pause(1200)
    const sent = writes()
    expect(sent.length).toBeGreaterThan(0)
    expect(sent[0].content).toBe(`mine, ${read}`)
    expect(sent[0].expect).toBe(sha(read))
    await f.leave()
  }, 30_000)
})
