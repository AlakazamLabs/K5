// @vitest-environment jsdom
//
// The new editors bring back the text that wasn't saved when a file was left;
// today's view does it on Show it.
// When somebody else's save is read while that text is being fetched, both are
// in the file afterwards: the save that follows never writes over theirs.

import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import { Profiler } from 'react'
import { afterEach, beforeAll, beforeEach, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, waitFor } from '@testing-library/react'
import { DaemonHttpError } from '@/lib/daemon-http-error'

const h = vi.hoisted(() => ({
  get: vi.fn(),
  post: vi.fn(),
  /** What each file's viewer does with a read's answer. */
  apply: new Map<string, (text: string) => void>(),
  /** While a file's kept text is fetched. */
  meanwhile: null as null | ((path: string) => Promise<void>),
  /** Called once, as React has drawn and before its effects run. */
  drawn: null as null | (() => void),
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
  startHostFileTextPoll: (o: { filePath: string; apply: (text: string) => void }) => {
    h.apply.set(o.filePath, o.apply)
    return () => undefined
  },
}))
vi.mock('@/lib/editor/save-model/drafts', async (importOriginal) => {
  const real = await importOriginal<typeof import('@/lib/editor/save-model/drafts')>()
  return {
    ...real,
    getDraft: async (...args: Parameters<typeof real.getDraft>) => {
      const draft = await real.getDraft(...args)
      if (draft) await h.meanwhile?.(args[1])
      return draft
    },
  }
})

import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { setEditorPreview } from '@/lib/editor/preview-switch'
import { putDraft } from '@/test-utils/kept-texts'
import { resetDraftsForTests } from '@/lib/editor/save-model/drafts'
import { sha256Hex } from '@/lib/editor/save-model/write'
import { FileViewerPane } from './FileViewerPane'

const BEGAN = 'first\nmiddle\nlast\n'
const MINE = 'first, mine\nmiddle\nlast\n'
const THEIRS = 'first\nmiddle\nlast, theirs\n'
const BOTH = 'first, mine\nmiddle\nlast, theirs\n'
/** The server's files: a view that closes may still write its own. */
let disk: Map<string, string>
/** Saves of the file, taken or refused. */
let saves: string[]
let nr = 0
const pause = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms))

beforeAll(async () => {
  await import('@/components/Editor/EditorFile')
  await import('@/components/Editor/EditorTab')
}, 60_000)

beforeEach(() => {
  globalThis.indexedDB = new IDBFactory()
  resetDraftsForTests()
  disk = new Map()
  saves = []
  h.apply.clear()
  h.meanwhile = null
  h.drawn = null
  h.get.mockReset()
  h.post.mockReset()
  h.get.mockImplementation(async (_scope: unknown, route: string, q: { path: string }) => {
    if (route === 'fs/read-file') return { content: disk.get(q.path) }
    throw new Error(`unexpected route ${route}`)
  })
  // As the server does it: a save that expects another text than the file has is refused.
  h.post.mockImplementation(async (_scope: unknown, route: string, body: { path: string; content: string; expect: string }) => {
    if (route !== 'fs/write-file') throw new Error(`unexpected route ${route}`)
    saves.push(body.path)
    const now = disk.get(body.path)!
    const sha256 = await sha256Hex(now)
    if (body.expect !== sha256) throw new DaemonHttpError('conflict', 409, 'file_changed', null, { error: 'conflict', code: 'file_changed', current: { sha256, content: now } })
    disk.set(body.path, body.content)
    return {}
  })
})
afterEach(async () => {
  cleanup()
  // What the closed view still writes is done before the next test.
  await pause(100)
  localStorage.clear()
})

it.each([
  ['markdown', 'md', 'nobody saved', false, 0],
  ['markdown', 'md', 'their save is read and drawn', true, 60],
  ['markdown', 'md', 'their save is read, and not drawn yet', true, 0],
  ['markdown', 'md', 'their save is drawn, and not in the editor yet', true, 'drawn'],
  ['code', 'ts', 'nobody saved', false, 0],
  ['code', 'ts', 'their save is read and drawn', true, 60],
  ['code', 'ts', 'their save is read, and not drawn yet', true, 0],
  ['code', 'ts', 'their save is drawn, and not in the editor yet', true, 'drawn'],
] as const)('%s (.%s): while the kept text is fetched, %s: nothing of anybody is lost', async (kind, ending, _when, saved, ms) => {
  const file = `/ws/both-${++nr}.${ending}`
  disk.set(file, BEGAN)
  setEditorPreview(kind, true)
  await putDraft('local', file, MINE, BEGAN)
  h.meanwhile = async () => {
    if (!saved) return
    disk.set(file, THEIRS)
    const drawn = new Promise<void>((ok) => (h.drawn = ok))
    h.apply.get(file)?.(THEIRS)
    if (ms === 'drawn') await drawn
    else if (ms > 0) await pause(ms)
  }
  const want = saved ? BOTH : MINE
  const onRender = (): void => {
    const tell = h.drawn
    h.drawn = null
    tell?.()
  }

  renderInPrimaryRoom(<Profiler id="pane" onRender={onRender}><FileViewerPane filePath={file} paneId="p" tabId="t" /></Profiler>)
  await waitFor(() => expect(saves).toContain(file), { timeout: 8_000 })
  await pause(2_500)

  expect(disk.get(file)).toBe(want)
  const shown = [...document.querySelectorAll('.cm-line')].map((l) => l.textContent).join('\n')
  expect(shown).toContain('first, mine')
  if (saved) expect(shown).toContain('last, theirs')
}, 20_000)

it.each([['markdown', 'md'], ['code', 'ts']] as const)('%s (.%s): their save is read at any step from the fetched text to the drawn one: no save lacks their line', async (kind, ending) => {
  setEditorPreview(kind, true)
  const lost: number[] = []
  for (let step = 0; step <= 20; step++) {
    const file = `/ws/step-${++nr}.${ending}`
    disk.set(file, BEGAN)
    await putDraft('local', file, MINE, BEGAN)
    h.meanwhile = async () => {
      const land = (left: number): void => {
        if (left > 0) return queueMicrotask(() => land(left - 1))
        disk.set(file, THEIRS)
        h.apply.get(file)?.(THEIRS)
      }
      land(step)
    }
    const view = renderInPrimaryRoom(<FileViewerPane filePath={file} paneId="p" tabId="t" />)
    await waitFor(() => expect(view.container.querySelector('.cm-content')?.textContent).toContain('first, mine'), { timeout: 8_000 })
    // ⌘S, not the save after a while: it is taken, or refused. Either way their line is in the file.
    fireEvent.keyDown(view.container.querySelector('.cm-content')!, { key: 's', code: 'KeyS', keyCode: 83, ctrlKey: true })
    await waitFor(() => expect(saves).toContain(file), { timeout: 8_000 })
    await pause(30)
    if (disk.get(file)?.includes('last, theirs') !== true) lost.push(step)
    view.unmount()
  }
  expect(lost).toEqual([])
}, 200_000)

it.each([
  ['just before Show it', true],
  ['right after Show it', false],
])('today’s view: their save is read %s: leaving the file writes nothing over it', async (_when, before) => {
  const file = `/ws/today-${++nr}.ts`
  disk.set(file, BEGAN)
  await putDraft('local', file, MINE, BEGAN)
  const view = renderInPrimaryRoom(<FileViewerPane filePath={file} paneId="p" tabId="t" />)
  const button = (): Element | null => document.querySelector('[data-action="show-leftover"]')
  await waitFor(() => expect(button()).not.toBeNull(), { timeout: 8_000 })
  const theirs = (): void => {
    disk.set(file, THEIRS)
    h.apply.get(file)?.(THEIRS)
  }
  if (before) theirs()
  fireEvent.click(button()!)
  if (!before) theirs()
  await pause(400)
  expect([...document.querySelectorAll('.cm-line')].map((l) => l.textContent).join('\n')).toContain('first, mine')

  view.unmount()
  await waitFor(() => expect(saves).toContain(file), { timeout: 8_000 })
  await pause(200)
  expect(disk.get(file)).toContain('last, theirs')
}, 20_000)
