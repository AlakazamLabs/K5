// @vitest-environment jsdom
//
// A file was left with text that wasn't saved, and has been removed since. Its
// path is opened again: the whole text comes back, not only what the file didn't
// have, on the screen, in this computer's store and in what is sent to the
// server. The new editors bring it back themselves, today's view on Show it.

import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import { afterEach, beforeAll, beforeEach, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, waitFor } from '@testing-library/react'
import { DaemonHttpError } from '@/lib/daemon-http-error'

const h = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn() }))
vi.mock('@/lib/daemon-cli', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: (...args: unknown[]) => h.get(...args),
  daemonCliPost: (...args: unknown[]) => h.post(...args),
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/host-file-text-poll', async (importOriginal) => ({ ...(await importOriginal<object>()), startHostFileTextPoll: () => () => undefined }))

import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { setEditorPreview } from '@/lib/editor/preview-switch'
import { putDraft } from '@/test-utils/kept-texts'
import { resetDraftsForTests } from '@/lib/editor/save-model/drafts'
import { sha256Hex } from '@/lib/editor/save-model/write'
import { FileViewerPane } from './FileViewerPane'

const BEGAN = 'first\nmiddle\nlast\n'
let file = ''
let nr = 0
/** What a save of the file would have written. */
let sent: string[]
const pause = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms))
const shown = (): string => [...document.querySelectorAll('.cm-line')].map((l) => l.textContent).join('\n')

/** The texts this computer keeps for the file. */
async function kept(): Promise<string[]> {
  const db = await new Promise<IDBDatabase>((ok, no) => {
    const q = indexedDB.open('k2.editor-drafts')
    q.onsuccess = () => ok(q.result)
    q.onerror = () => no(q.error)
  })
  const rows = await new Promise<{ path: string; text: string }[]>((ok, no) => {
    const q = db.transaction('drafts').objectStore('drafts').getAll()
    q.onsuccess = () => ok(q.result as { path: string; text: string }[])
    q.onerror = () => no(q.error)
  })
  db.close()
  return rows.filter((r) => r.path === file).map((r) => r.text)
}

beforeAll(async () => {
  await import('@/components/Editor/EditorFile')
  await import('@/components/Editor/EditorTab')
}, 60_000)

beforeEach(() => {
  globalThis.indexedDB = new IDBFactory()
  resetDraftsForTests()
  sent = []
  h.get.mockReset()
  h.post.mockReset()
  h.get.mockImplementation(async (_scope: unknown, route: string) => {
    if (route === 'fs/read-file') throw new DaemonHttpError('File not found', 400, 'not_found', null, { error: 'File not found', code: 'not_found' })
    throw new Error(`unexpected route ${route}`)
  })
  // No save goes through, so nothing but the text itself can clear what is kept.
  h.post.mockImplementation(async (_scope: unknown, route: string, body: { path: string; content: string }) => {
    if (route !== 'fs/write-file') throw new Error(`unexpected route ${route}`)
    if (body.path === file) sent.push(body.content)
    throw Object.assign(new Error('not now'), { status: 503 })
  })
})
afterEach(async () => {
  cleanup()
  // What the closed view still writes is done before the next test.
  await pause(100)
  localStorage.clear()
})

const TEXTS = [
  ['lines added at the end', `${BEGAN}one more\n`, BEGAN],
  ['lines added at the start', `one more\n${BEGAN}`, BEGAN],
  ['a line changed in the middle', 'first\nmiddle, mine\nlast\n', BEGAN],
  ['a line taken out', 'first\nlast\n', BEGAN],
  ['guard: a file that never existed', 'first\none more\n', null],
] as const
const VIEWS = [['the new markdown editor', 'markdown', 'md'], ['the new code editor', 'code', 'ts'], ['today’s view', null, 'ts']] as const

it.each(VIEWS.flatMap(([view, kind, ending]) => TEXTS.map(([what, mine, base]) => [view, what, kind, ending, mine, base] as const)))('%s, %s: the whole text comes back and stays kept', async (_view, _what, kind, ending, mine, base) => {
  file = `/ws/gone-${++nr}.${ending}`
  if (kind) setEditorPreview(kind, true)
  await putDraft('local', file, mine, base)
  expect(await kept()).toEqual([mine])

  const view = renderInPrimaryRoom(<FileViewerPane filePath={file} paneId="p" tabId="t" />)
  if (!kind) {
    const button = (): Element | null => document.querySelector('[data-action="show-leftover"]')
    await waitFor(() => expect(button()).not.toBeNull(), { timeout: 8_000 })
    fireEvent.click(button()!)
  }
  await waitFor(() => expect(shown()).not.toBe(''), { timeout: 8_000 })
  // Past the time after which what is on the screen is kept anew, and saved.
  await pause(2_500)
  const [seen, stored] = [shown(), await kept()]
  view.unmount()
  await pause(300)

  expect({ seen, stored, sent: [...new Set(sent)].filter((t) => t !== mine) }).toEqual({ seen: mine, stored: [mine], sent: [] })
}, 30_000)

it.each(VIEWS)('guard: %s: somebody makes the file again before the text is saved: neither text is lost', async (_view, kind, ending) => {
  file = `/ws/again-${++nr}.${ending}`
  const mine = `${BEGAN}one more\n`
  const theirs = 'made again by somebody else\n'
  let disk = theirs
  if (kind) setEditorPreview(kind, true)
  await putDraft('local', file, mine, BEGAN)
  // As the server does it: a save that expects no file, or another text, is refused.
  h.post.mockImplementation(async (_scope: unknown, route: string, body: { path: string; content: string; expect: string }) => {
    if (route !== 'fs/write-file' || body.path !== file) throw new Error(`unexpected ${route}`)
    const sha256 = await sha256Hex(disk)
    if (body.expect !== sha256) {
      const code = body.expect === 'absent' ? 'file_exists' : 'file_changed'
      throw new DaemonHttpError('conflict', 409, code, null, { error: 'conflict', code, current: { sha256, content: disk } })
    }
    disk = body.content
    return {}
  })

  const view = renderInPrimaryRoom(<FileViewerPane filePath={file} paneId="p" tabId="t" />)
  if (!kind) {
    const button = (): Element | null => document.querySelector('[data-action="show-leftover"]')
    await waitFor(() => expect(button()).not.toBeNull(), { timeout: 8_000 })
    fireEvent.click(button()!)
  }
  await waitFor(() => expect(shown()).toContain('one more'), { timeout: 8_000 })
  await pause(2_500)
  view.unmount()
  await pause(500)

  expect(disk).toContain('made again by somebody else')
  // Beside theirs in the file, or still kept here.
  const all = [disk, ...(await kept())]
  expect(all.some((t) => ['first', 'middle', 'last', 'one more'].every((l) => t.split('\n').includes(l)))).toBe(true)
}, 30_000)
