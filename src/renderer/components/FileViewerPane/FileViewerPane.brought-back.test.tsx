// @vitest-environment jsdom
//
// The new editors bring back the text that wasn't saved when a file was left.
// A read of the file that lands in the same moment must leave it alone: on the
// screen, in this computer's store, and in what is sent to the server.

import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import { afterEach, beforeAll, beforeEach, expect, it, vi } from 'vitest'
import { cleanup, waitFor } from '@testing-library/react'

const h = vi.hoisted(() => ({
  get: vi.fn(),
  post: vi.fn(),
  /** What the file viewer does with a read's answer. */
  apply: null as null | ((text: string) => void),
  /** Once the kept text is there: when an answer lands. 0: before the next render. */
  reads: [] as number[],
  landed: 0,
}))
vi.mock('@/lib/daemon-cli', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: (...args: unknown[]) => h.get(...args),
  daemonCliPost: (...args: unknown[]) => h.post(...args),
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/host-file-text-poll', async (importOriginal) => ({
  ...(await importOriginal<object>()),
  startHostFileTextPoll: (o: { apply: (text: string) => void }) => {
    h.apply = o.apply
    return () => undefined
  },
}))
vi.mock('@/lib/editor/save-model/drafts', async (importOriginal) => {
  const real = await importOriginal<typeof import('@/lib/editor/save-model/drafts')>()
  const land = (): void => {
    h.landed++
    h.apply?.(DISK)
  }
  /** After the editor has put the text in, before React draws it. */
  const soon = (steps: number): void => (steps > 0 ? queueMicrotask(() => soon(steps - 1)) : land())
  return {
    ...real,
    getDraft: async (...args: Parameters<typeof real.getDraft>) => {
      const draft = await real.getDraft(...args)
      if (draft) for (const [i, ms] of h.reads.entries()) ms === 0 ? soon(4 + i) : setTimeout(land, ms)
      return draft
    },
  }
})

import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { setEditorPreview } from '@/lib/editor/preview-switch'
import { putDraft } from '@/test-utils/kept-texts'
import { resetDraftsForTests } from '@/lib/editor/save-model/drafts'
import { FileViewerPane } from './FileViewerPane'

const DISK = 'as saved\n'
const MINE = 'as saved\nnot saved yet'
let file = ''
let nr = 0
let sent: string[]

const pause = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms))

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
  h.apply = null
  h.landed = 0
  h.get.mockReset()
  h.post.mockReset()
  h.get.mockImplementation(async (_scope: unknown, route: string) => {
    if (route === 'fs/read-file') return { content: DISK }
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

const KINDS = [['markdown', 'md'], ['code', 'ts']] as const
it.each(
  KINDS.flatMap(([kind, ending]) =>
    ([
      ['no read lands', []],
      ['a read lands before the text is drawn', [0]],
      ['two reads land before the text is drawn', [0, 0]],
      ['a read lands before the text is kept anew', [100]],
      ['reads land before and after it is drawn', [0, 100, 400]],
    ] as const).map(([when, reads]) => [kind, when, ending, reads] as const),
  ),
)('%s: the text that wasn’t saved comes back and stays: %s', async (kind, _when, ending, reads) => {
  file = `/ws/notes-${++nr}.${ending}`
  h.reads = [...reads]
  setEditorPreview(kind, true)
  await putDraft('local', file, MINE, DISK)
  expect(await kept()).toEqual([MINE])

  renderInPrimaryRoom(<FileViewerPane filePath={file} paneId="p" tabId="t" />)
  await waitFor(() => expect(sent.length).toBeGreaterThan(0), { timeout: 8_000 })
  await pause(1_200)

  expect(h.landed).toBe(reads.length)
  expect(document.querySelector('.cm-content')?.textContent).toContain('not saved yet')
  expect(await kept()).toEqual([MINE])
  expect([...new Set(sent)]).toEqual([MINE])
}, 20_000)
