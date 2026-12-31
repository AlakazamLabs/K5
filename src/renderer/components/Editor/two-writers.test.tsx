// @vitest-environment jsdom
// Two people save the same plain file. The server here keeps a real file and
// checks `expect` as `fs/write-file` does; the editor, its hook and its
// reducer are the real ones. Whatever is pressed, a save someone else made
// leaves the file only when the person says so, and your own text stays.

import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import { useState } from 'react'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const post = vi.fn()
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliPost: (...a: unknown[]) => post(...a),
}))

import { DaemonHttpError } from '@/lib/daemon-http-error'
import { getDraft, OWN_DRAFTS, resetDraftsForTests } from '@/lib/editor/save-model/drafts'
import { restoreDraft } from '@/lib/editor/save-model/useSaveModel'
import { leaveWrite, sha256Hex } from '@/lib/editor/save-model/write'
import { RoomProvider } from '@/components/Room/RoomContext'
import { EditorFile } from './EditorFile'

const scope = { hostKey: 'local', connectionKey: 'local' } as never
const PATH = '/ws/quill/README.md'
const COPY = '/ws/quill/README (copy).md'
const START = 'A\nB\nC\nD\n'
const MINE = 'A mine\nB\nC\nD\n'
const THEIRS = 'A\nB\nC\nD theirs\n'
const BOTH = 'A mine\nB\nC\nD theirs\n'

const disk = new Map<string, string>()
/** Holds the next write's answer until it's called. */
let gate: Promise<void> | null = null
let offline = false
const openFileAsTab = vi.fn()

async function server(_scope: unknown, route: string, body: { path: string; content: string; expect?: string }): Promise<unknown> {
  if (route !== 'fs/write-file') throw new Error(`unexpected route ${route}`)
  if (offline) throw new Error('failed to fetch')
  const now = disk.get(body.path)
  const g = gate
  gate = null
  const refuse = async (code: string): Promise<never> => {
    if (g) await g
    const current = now === undefined ? undefined : { sha256: hash, content: now }
    throw new DaemonHttpError('conflict', 409, code, null, { error: 'conflict', code, ...(current ? { current } : {}) })
  }
  const hash = now === undefined ? '' : await sha256Hex(now)
  if (body.expect === 'absent' && now !== undefined) await refuse('file_exists')
  if (body.expect && body.expect !== 'absent') {
    if (now === undefined) await refuse('file_missing')
    if (hash !== body.expect) await refuse('file_changed')
  }
  disk.set(body.path, body.content)
  if (g) await g
  return { ok: true }
}

/** What the tab holds, as the pane's save-on-close reads it. */
let tab = { text: '', base: '' }
function Pane({ initial, absent = false }: { initial: string; absent?: boolean }): React.JSX.Element {
  const [base, setBase] = useState(initial)
  const [edited, setEdited] = useState<string | null>(null)
  const text = edited ?? base
  tab = { text, base }
  return (
    <EditorFile
      {...{ scope, filePath: PATH, kind: 'markdown', base, baseAbsent: absent, locked: false, text, setText: setEdited, setBase, readOnly: null, cursor: { line: 1, col: 1 }, width: 1440 }}
      renderEditor={(o) => <textarea data-testid="ta" value={text} readOnly={o.readOnly} onChange={(e) => setEdited(e.target.value)} />}
    />
  )
}

const ta = (): HTMLTextAreaElement => screen.getByTestId('ta') as HTMLTextAreaElement
const type = (v: string): void => void fireEvent.change(ta(), { target: { value: v } })
const cmdS = (): void => void fireEvent.keyDown(ta(), { key: 's', metaKey: true })
const bar = (): HTMLElement => screen.getByTestId('ed-save-notice')
const kind = (): string | null => screen.queryByTestId('ed-save-notice')?.getAttribute('data-kind') ?? null
const word = (): string => screen.getByTestId('ed-stat-save').textContent ?? ''
const click = (action: string): void => void fireEvent.click(bar().querySelector(`[data-action="${action}"]`) as HTMLElement)
const idle = (): Promise<void> => act(async () => void (await new Promise((r) => setTimeout(r, 1100))))

/** Mine is typed, theirs lands first, and my save merges. */
async function meet(): Promise<void> {
  render(<RoomProvider room={{ tabs: { getState: () => ({ openFileAsTab }) } } as never}><Pane initial={START} /></RoomProvider>)
  type(MINE)
  disk.set(PATH, THEIRS)
  cmdS()
  await waitFor(() => expect(kind()).toBe('merged'))
  expect(ta().value).toBe(BOTH)
}
async function undone(): Promise<void> {
  await meet()
  click('undo-theirs')
  await waitFor(() => expect(kind()).toBe('undone'))
  expect(ta().value).toBe(MINE)
}

beforeEach(() => {
  globalThis.indexedDB = new IDBFactory()
  resetDraftsForTests()
  disk.clear()
  disk.set(PATH, START)
  gate = null
  offline = false
  openFileAsTab.mockReset()
  post.mockReset()
  post.mockImplementation(server)
})
afterEach(() => cleanup())

describe('guard: after Undo their save, their save stays in the file until you choose', () => {
  it('waiting, typing on, leaving the editor and ⌘S all write nothing', async () => {
    await undone()
    await idle()
    expect(disk.get(PATH)).toBe(THEIRS)
    type(`${MINE}more\n`)
    await idle()
    fireEvent.focusOut(ta(), { relatedTarget: null })
    cmdS()
    await idle()
    expect(disk.get(PATH)).toBe(THEIRS)
    expect(ta().value).toBe(`${MINE}more\n`)
    expect(kind()).toBe('undone')
    expect(word()).toMatch(/^Not saved/)
    expect(screen.getByTestId('editor-file').hasAttribute('data-dirty')).toBe(true)
  })

  it('the same once the merged text was saved', async () => {
    await meet()
    await waitFor(() => expect(disk.get(PATH)).toBe(BOTH), { timeout: 2000 })
    await waitFor(() => expect(word()).toBe('Merged · Saved'))
    click('undo-theirs')
    await idle()
    expect(ta().value).toBe(MINE)
    expect(disk.get(PATH)).toBe(BOTH)
  })

  it('the same when pressed while the merged text is being saved', async () => {
    await meet()
    let land = (): void => undefined
    gate = new Promise<void>((r) => (land = r))
    cmdS()
    await waitFor(() => expect(disk.get(PATH)).toBe(BOTH))
    click('undo-theirs')
    await act(async () => land())
    await idle()
    expect(ta().value).toBe(MINE)
    expect(disk.get(PATH)).toBe(BOTH)
    expect(kind()).toBe('undone')
    click('replace-theirs')
    await waitFor(() => expect(disk.get(PATH)).toBe(MINE))
  })

  it('the same when yet another save lands at that moment: all three come back', async () => {
    await meet()
    const later = 'A\nB\nC later\nD theirs\n'
    disk.set(PATH, later)
    let land = (): void => undefined
    gate = new Promise<void>((r) => (land = r))
    const before = post.mock.calls.length
    cmdS()
    await waitFor(() => expect(post.mock.calls.length).toBe(before + 1))
    click('undo-theirs')
    await act(async () => land())
    await idle()
    expect(ta().value).toBe(MINE)
    expect(disk.get(PATH)).toBe(later)
    click('redo-merge')
    await waitFor(() => expect(ta().value).toBe('A mine\nB\nC later\nD theirs\n'))
    click('use-theirs')
    expect(ta().value).toBe(later)
  })

  it('closing the tab writes nothing and keeps your text; opening it again brings both', async () => {
    await undone()
    const { text, base } = tab
    cleanup()
    const r = await leaveWrite(scope, OWN_DRAFTS, PATH, text, base)
    expect(r.written).toBe(false)
    expect(disk.get(PATH)).toBe(THEIRS)
    const d = await getDraft(OWN_DRAFTS, PATH)
    expect(d?.text).toBe(MINE)
    expect(restoreDraft(d!, THEIRS, false)?.text).toBe(BOTH)
  })

  it('the same for a new file that met one of theirs', async () => {
    disk.delete(PATH)
    render(<Pane initial="" absent />)
    type('Mine.\n')
    disk.set(PATH, 'Theirs.\n')
    cmdS()
    await waitFor(() => expect(kind()).toBe('merged'))
    click('undo-theirs')
    await idle()
    expect(ta().value).toBe('Mine.\n')
    expect(disk.get(PATH)).toBe('Theirs.\n')
  })
})

describe('the choices after Undo their save', () => {
  it('guard: Save a copy is the highlighted one, replacing is last and plain, and the bar takes no focus: Enter types', async () => {
    await meet()
    ta().focus()
    click('undo-theirs')
    await waitFor(() => expect(kind()).toBe('undone'))
    const buttons = [...bar().querySelectorAll('[data-action]')]
    expect(buttons.map((b) => b.getAttribute('data-action'))).toEqual(['save-copy', 'redo-merge', 'replace-theirs'])
    // Only the choice that loses nothing is highlighted.
    const [copy, back, replace] = buttons.map((b) => b.className)
    expect(replace).toBe(back)
    expect(copy).not.toBe(back)
    expect(document.activeElement).toBe(ta())
    fireEvent.keyDown(ta(), { key: 'Enter' })
    await idle()
    expect(disk.get(PATH)).toBe(THEIRS)
  })

  it('Replace their save writes your text, once, and typing saves on its own again', async () => {
    await undone()
    click('replace-theirs')
    await waitFor(() => expect(disk.get(PATH)).toBe(MINE))
    await waitFor(() => expect(kind()).toBeNull())
    expect(word()).toBe('Saved')
    type(`${MINE}more\n`)
    await waitFor(() => expect(disk.get(PATH)).toBe(`${MINE}more\n`), { timeout: 2000 })
  })

  it('guard: Replace their save never replaces a later save it didn’t show', async () => {
    await undone()
    disk.set(PATH, 'A\nB\nC later\nD theirs\n')
    click('replace-theirs')
    await waitFor(() => expect(kind()).toBe('merged'))
    expect(ta().value).toBe('A mine\nB\nC later\nD theirs\n')
    await waitFor(() => expect(disk.get(PATH)).toBe('A mine\nB\nC later\nD theirs\n'), { timeout: 2000 })
  })

  it('Replace their save that fails keeps your text, and Retry does it', async () => {
    await undone()
    offline = true
    click('replace-theirs')
    await waitFor(() => expect(kind()).toBe('failed'))
    expect(ta().value).toBe(MINE)
    offline = false
    click('retry')
    await waitFor(() => expect(disk.get(PATH)).toBe(MINE))
  })

  it('Save a copy keeps your text beside the file, and the other choices stay', async () => {
    await undone()
    click('save-copy')
    await waitFor(() => expect(disk.get(COPY)).toBe(MINE))
    await waitFor(() => expect(kind()).toBe('copied'))
    expect([...bar().querySelectorAll('[data-action]')].map((b) => b.getAttribute('data-action'))).toEqual(['open-copy', 'redo-merge', 'replace-theirs'])
    // The bottom line says the text is safe, in the calm tone, while it is the copy's text; the file's mark stays.
    expect(word()).toBe('Saved as a copy')
    expect(document.querySelector('.ed-status [data-tone]')?.getAttribute('data-tone')).toBe('ok')
    expect(screen.getByTestId('editor-file').hasAttribute('data-dirty')).toBe(true)
    click('open-copy')
    expect(openFileAsTab.mock.calls).toEqual([[COPY]])
    expect(ta().value).toBe(MINE)
    await idle()
    expect(disk.get(PATH)).toBe(THEIRS)
    type(`${MINE}more\n`)
    expect(word()).toBe('Not saved: the file still has their save')
  })

  it('guard: a copy that fails offers no Retry that would write over theirs', async () => {
    await undone()
    offline = true
    click('save-copy')
    await waitFor(() => expect(kind()).toBe('copy-failed'))
    offline = false
    expect(bar().querySelector('[data-action="retry"]')).toBeNull()
    click('save-copy')
    await waitFor(() => expect(disk.get(COPY)).toBe(MINE))
    expect(disk.get(PATH)).toBe(THEIRS)
  })

  it('Bring their save back merges again, with what you typed since', async () => {
    await undone()
    type('A mine\nB\nC since\nD\n')
    click('redo-merge')
    await waitFor(() => expect(kind()).toBe('merged'))
    const all = 'A mine\nB\nC since\nD theirs\n'
    expect(ta().value).toBe(all)
    await waitFor(() => expect(disk.get(PATH)).toBe(all), { timeout: 2000 })
  })
})
