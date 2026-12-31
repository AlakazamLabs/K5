// @vitest-environment jsdom
//
// Saving in the usual viewer (the new editors' switches off, the default):
// ⌘S and a host's Save button never write over another save without a word,
// text typed while a save is on its way stays, and a save that fails says so
// (useCheckedSave.tsx).

import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import { createHash } from 'node:crypto'
import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { CliTimeoutError } from '@/lib/daemon-cli'

const daemonCliGet = vi.hoisted(() => vi.fn())
const daemonCliPost = vi.hoisted(() => vi.fn())
vi.mock('@/lib/daemon-cli', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/daemon-cli')>()
  return {
    ...actual,
    daemonCliGet: (...args: unknown[]) => daemonCliGet(...args),
    // As the request layer does it: right before the request leaves.
    daemonCliPost: (...args: unknown[]) => ((args[3] as { onSent?: () => void } | undefined)?.onSent?.(), daemonCliPost(...args)),
  }
})
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async () => null),
}))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
// CodeMirror doesn't type in jsdom: a textarea stands in, with its ⌘S.
vi.mock('./CodeEditor', () => ({
  getLanguageName: () => 'Plain Text',
  CodeEditor: (props: { code: string; readOnly?: boolean; onChange?: (c: string) => void; onSave?: (c: string) => void }) => (
    <textarea
      data-testid="fake-editor"
      value={props.code}
      readOnly={props.readOnly}
      onChange={(e) => props.onChange?.(e.target.value)}
      onKeyDown={(e) => {
        if (e.key !== 's' || !e.metaKey) return
        e.stopPropagation()
        props.onSave?.(e.currentTarget.value)
      }}
    />
  ),
}))
vi.mock('@/components/Editor/CompareView', () => ({
  CompareView: (p: { before: string; now: string }) => <div data-testid="compare" data-before={p.before} data-now={p.now} />,
}))

import { primaryScope } from '@/kessel/server-scope'
import { useConnectHostStore } from '@/stores/connect-host'
import { RoomProvider } from '@/components/Room/RoomContext'
import { primaryRoom } from '@/stores/room'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { useTabsStore } from '@/stores/tabs'
import { useToastStore } from '@/stores/toast'
import { getDraft, OWN_DRAFTS, resetDraftsForTests } from '@/lib/editor/save-model/drafts'
import { sha256Hex } from '@/lib/editor/save-model/write'
import { FileViewerPane, type FileViewerHandle } from './FileViewerPane'
import type { Item, PaneGroup, Tab } from '@/stores/tabs'

const FILE = '/ws/a.txt'
const READ = 'one\n'
const MINE = 'one\nmine\n'
const THEIRS = 'one\ntheirs\n'

/** The server's files, written as the daemon writes them: an `expect` that
 *  doesn't match refuses, a write without one goes through. */
let disk: Map<string, string>
let sent: Array<{ path: string; content: string; expect?: string }>
/** A slow server: the next answers wait for it. */
let slow: Promise<void> | null
let broken: string | null
/** No answer comes: the request is given up at its time limit, if it has one.
 *  `landed`: the server wrote all the same. */
let silent: null | 'landed' | 'lost'
/** A server from before `expect`: it doesn't know the field. */
let old: boolean

const settle = (ms = 40): Promise<void> => act(() => new Promise<void>((r) => setTimeout(r, ms)))
const editor = (): HTMLTextAreaElement => screen.getByTestId('fake-editor') as HTMLTextAreaElement
const type = (text: string): boolean => fireEvent.change(editor(), { target: { value: text } })
const cmdS = async (): Promise<void> => {
  fireEvent.keyDown(editor(), { key: 's', metaKey: true })
  await settle()
}
const button = (name: string): HTMLElement => screen.getByRole('button', { name })
const press = async (name: string): Promise<void> => {
  fireEvent.click(button(name))
  await settle()
}
const modified = (): boolean => screen.queryByText('Modified') !== null
/** The bar's choices in order, and the highlighted one. */
const choices = (): HTMLElement[] => [...document.querySelectorAll<HTMLElement>('[data-testid="file-viewer-save-notice"] [data-action]')]
const buttons = (): (string | null)[] => choices().map((b) => b.textContent)
const highlighted = (): (string | null)[] => {
  const plain = choices().at(-1)?.className
  return choices().filter((b) => b.className !== plain).map((b) => b.textContent)
}
const bar = (): string => screen.queryByTestId('file-viewer-save-notice')?.textContent ?? ''

beforeEach(() => {
  globalThis.indexedDB = new IDBFactory()
  resetDraftsForTests()
  window.localStorage.clear()
  useToastStore.setState({ toasts: [] })
  disk = new Map([[FILE, READ]])
  sent = []
  slow = null
  broken = null
  silent = null
  old = false
  daemonCliGet.mockReset()
  daemonCliPost.mockReset()
  daemonCliGet.mockImplementation(async (_scope: unknown, route: string, q: { path: string }) => {
    if (route !== 'fs/read-file') throw new Error(`unexpected route ${route}`)
    const content = disk.get(q.path)
    if (content === undefined) throw new DaemonHttpError('No such file', 400, 'not_found', null, { error: 'No such file', code: 'not_found' })
    return { content }
  })
  daemonCliPost.mockImplementation(async (_scope: unknown, route: string, body: { path: string; content: string; expect?: string }, opts?: { timeoutMs?: number }) => {
    if (route !== 'fs/write-file') throw new Error(`unexpected route ${route}`)
    sent.push(body)
    if (silent) {
      if (silent === 'landed') disk.set(body.path, body.content)
      return new Promise((_, no) => {
        if (opts?.timeoutMs) setTimeout(() => no(new CliTimeoutError(route, opts.timeoutMs!)), 10)
      })
    }
    if (slow) await slow
    if (broken) throw new Error(broken)
    const now = disk.get(body.path)
    if (body.expect !== undefined && !old) {
      const code = now === undefined ? (body.expect === 'absent' ? null : 'file_missing') : body.expect === 'absent' ? 'file_exists' : (await sha256Hex(now)) === body.expect ? null : 'file_changed'
      if (code) throw new DaemonHttpError('conflict', 409, code, null, { error: 'conflict', code, ...(now === undefined ? {} : { current: { sha256: await sha256Hex(now), content: now } }) })
    }
    disk.set(body.path, body.content)
    return {}
  })
})
afterEach(async () => {
  cleanup()
  // Its leave write is done before the next test.
  await settle()
})

async function open(file = FILE): Promise<{ handle: React.RefObject<FileViewerHandle | null>; unmount: () => void }> {
  const item: Item = { id: 'p', type: 'file-viewer', data: { filePath: file }, pinned: false }
  const pg: PaneGroup = { id: 'pg', items: [item], activeItemIndex: 0 }
  const tab: Tab = { id: 't', title: 't', mosaicTree: pg.id, paneGroups: new Map([[pg.id, pg]]) }
  useTabsStore.setState({ tabs: [tab], activeTabId: 't', splitCount: 1, extraGroups: [], activeGroupIndex: 0 })
  const handle = React.createRef<FileViewerHandle | null>()
  const view = renderInPrimaryRoom(<FileViewerPane filePath={file} paneId="p" paneGroupId="pg" tabId="t" commandRef={handle} />)
  if (file.endsWith('.md')) {
    await settle()
    fireEvent.click(screen.getByRole('button', { name: /^(Edit|Raw|Source)$/i }))
  }
  await screen.findByTestId('fake-editor')
  await settle()
  return { handle, unmount: view.unmount }
}

describe('Save in the usual viewer', () => {
  for (const file of ['/ws/a.txt', '/ws/a.ts', '/ws/a.json'])
    it(`guard: ${file}: another save landed while text was unsaved: ⌘S writes nothing, says so, and the text stays`, async () => {
      disk.set(file, READ)
      await open(file)
      type(MINE)
      disk.set(file, THEIRS)
      await cmdS()
      expect(sent).toHaveLength(1)
      expect({ disk: disk.get(file), editor: editor().value, modified: modified() }).toEqual({ disk: THEIRS, editor: MINE, modified: true })
      expect(bar()).toContain('was changed while you had unsaved text.')
      expect(buttons()).toEqual(['Look at their version', 'Save a copy'])
      // Again: still refused.
      await cmdS()
      expect(disk.get(file)).toBe(THEIRS)
    })

  it('guard: the same through a host’s own Save button', async () => {
    const { handle } = await open()
    type(MINE)
    await settle()
    disk.set(FILE, THEIRS)
    await act(() => handle.current!.save())
    expect({ disk: disk.get(FILE), editor: editor().value }).toEqual({ disk: THEIRS, editor: MINE })
    expect(bar()).not.toBe('')
  })

  it('guard: the base is the text the edit began from, also after Refresh read the other save', async () => {
    await open()
    type(MINE)
    disk.set(FILE, THEIRS)
    await act(async () => void fireEvent.click(document.querySelector('[title^="Refresh"], [aria-label^="Refresh"]')!))
    await settle()
    expect(editor().value).toBe(MINE)
    await cmdS()
    expect(disk.get(FILE)).toBe(THEIRS)
    expect(bar()).not.toBe('')
  })

  it('guard: text typed while a save is on its way stays, still marked as modified; the next save starts from what was written', async () => {
    await open()
    type(MINE)
    let answer = (): void => {}
    slow = new Promise((r) => (answer = r))
    await cmdS()
    const more = `${MINE}typed during the save\n`
    type(more)
    await settle()
    await act(async () => answer())
    await settle()
    expect({ disk: disk.get(FILE), editor: editor().value, modified: modified() }).toEqual({ disk: MINE, editor: more, modified: true })
    slow = null
    await cmdS()
    expect(sent.at(-1)!.expect).toBe(await sha256Hex(MINE))
    expect({ disk: disk.get(FILE), modified: modified() }).toEqual({ disk: more, modified: false })
    expect(bar()).toBe('')
  })

  it('guard: ⌘S twice before the first answer: one after the other, and the second is no conflict', async () => {
    await open()
    type(MINE)
    let answer = (): void => {}
    slow = new Promise((r) => (answer = r))
    await cmdS()
    type(`${MINE}more\n`)
    await cmdS()
    expect(sent).toHaveLength(1)
    await act(async () => answer())
    await settle()
    expect({ disk: disk.get(FILE), bar: bar(), modified: modified() }).toEqual({ disk: `${MINE}more\n`, bar: '', modified: false })
  })

  it('guard: the tab closed while a save is on its way: what was typed since is written, with no word of a conflict', async () => {
    const { unmount } = await open()
    type(MINE)
    let answer = (): void => {}
    slow = new Promise((r) => (answer = r))
    await cmdS()
    type(`${MINE}more\n`)
    await settle()
    unmount()
    await act(async () => answer())
    await settle(80)
    expect(disk.get(FILE)).toBe(`${MINE}more\n`)
    expect(useToastStore.getState().toasts).toEqual([])
  })

  it('guard: a save that fails says so and keeps the text and the mark; Try again saves', async () => {
    await open()
    type(MINE)
    broken = 'No space left on device (os error 28)'
    await cmdS()
    expect(bar()).toContain('Couldn’t save a.txt: the drive is full.')
    expect({ disk: disk.get(FILE), editor: editor().value, modified: modified() }).toEqual({ disk: READ, editor: MINE, modified: true })
    // What to do about it, and a copy, the first time already. A copy on a full drive fails too, and says so.
    expect(bar()).toContain('Free up some space, then try again. Your text stays here.')
    expect(buttons()).toEqual(['Retry', 'Save a copy'])
    await press('Save a copy')
    expect(bar()).toContain('Couldn’t save a copy: the drive is full.')
    expect(editor().value).toBe(MINE)
    broken = null
    await press('Retry')
    expect({ disk: disk.get(FILE), bar: bar(), modified: modified() }).toEqual({ disk: MINE, bar: '', modified: false })
  })

  it('guard: the file was deleted meanwhile: ⌘S asks before it makes it again', async () => {
    await open()
    type(MINE)
    disk.delete(FILE)
    await cmdS()
    expect(disk.has(FILE)).toBe(false)
    expect(bar()).toContain('a.txt was deleted or moved.')
    expect(button('Save it again').title).toBe('Makes a.txt again in the same folder')
    await press('Save it again')
    expect({ disk: disk.get(FILE), bar: bar(), modified: modified() }).toEqual({ disk: MINE, bar: '', modified: false })
  })

  it('guard: a file opened before it was there: ⌘S never writes over one that came since', async () => {
    await open('/ws/new.txt')
    type(MINE)
    disk.set('/ws/new.txt', THEIRS)
    await cmdS()
    expect({ disk: disk.get('/ws/new.txt'), editor: editor().value }).toEqual({ disk: THEIRS, editor: MINE })
  })

  it('guard: the ways out of a conflict: look beside, save under another name, take theirs and back; taking or replacing theirs is only offered after looking, and checked too', async () => {
    await open()
    type(MINE)
    disk.set(FILE, THEIRS)
    await cmdS()
    expect(screen.queryByRole('button', { name: 'Replace their save' })).toBeNull()
    await press('Save a copy')
    expect([disk.get('/ws/a (copy).txt'), disk.get(FILE), editor().value]).toEqual([MINE, THEIRS, MINE])
    expect(buttons()).toEqual(['Open the copy'])
    const opened = vi.spyOn(useTabsStore.getState(), 'openFileAsTab').mockReturnValue('opened')
    await press('Open the copy')
    expect(opened.mock.calls).toEqual([['/ws/a (copy).txt']])
    opened.mockRestore()
    await cmdS()
    await press('Look at their version')
    const c = await screen.findByTestId('compare')
    expect([c.dataset.before, c.dataset.now]).toEqual([MINE, THEIRS])
    // Looking: the choice that loses nothing is highlighted, replacing is last, and the line says what each drops.
    expect(buttons()).toEqual(['Save a copy', 'Back to my text', 'Use their version', 'Replace their save'])
    expect(highlighted()).toEqual(['Save a copy'])
    expect(bar()).toContain('Nothing is written until you choose. Using theirs drops your text; replacing drops theirs.')
    expect(document.querySelector('[data-testid="file-viewer-save-notice"]')!.contains(document.activeElement)).toBe(false)
    await press('Back to my text')
    expect(screen.queryByTestId('compare')).toBeNull()
    expect(screen.queryByRole('button', { name: 'Use their version' })).toBeNull()
    await press('Look at their version')
    await press('Use their version')
    expect([editor().value, modified(), disk.get(FILE)]).toEqual([THEIRS, false, THEIRS])
    // (It never was in the file: this viewer saves only when asked.)
    expect(bar()).toContain('Your text isn’t shown any more. Undo brings it back.')
    await press('Undo')
    expect([editor().value, modified()]).toEqual([MINE, true])
  })

  it('guard: replacing theirs: refused when a third save came since they looked', async () => {
    await open()
    type(MINE)
    disk.set(FILE, THEIRS)
    await cmdS()
    await press('Look at their version')
    disk.set(FILE, 'a third\n')
    await press('Replace their save')
    expect(disk.get(FILE)).toBe('a third\n')
    await press('Look at their version')
    await press('Replace their save')
    expect({ disk: disk.get(FILE), bar: bar(), modified: modified() }).toEqual({ disk: MINE, bar: '', modified: false })
  })

  it('guard: nobody else saved: ⌘S writes, also with Windows line ends and a byte order mark, and on a server from before the check', async () => {
    const odd = '\uFEFFone\r\ntwo\r\n'
    disk.set(FILE, odd)
    await open()
    type(`${odd}three\r\n`)
    await cmdS()
    expect(sent[0].expect).toBe(await sha256Hex(odd))
    // (The field gives plain line ends back, as the real editor does.)
    expect({ disk: disk.get(FILE), bar: bar(), modified: modified() }).toEqual({ disk: '\uFEFFone\ntwo\nthree\n', bar: '', modified: false })
    old = true
    type('x\n')
    await cmdS()
    expect({ disk: disk.get(FILE), bar: bar(), modified: modified() }).toEqual({ disk: 'x\n', bar: '', modified: false })
  })
})

describe('the pane shows another file while a save is on its way', () => {
  const B = '/ws/b.txt'
  const B_TEXT = 'the other file\n'
  const pane = (file: string): React.JSX.Element => <FileViewerPane filePath={file} paneId="p" paneGroupId="pg" tabId="t" />
  const inRoom = (file: string): React.JSX.Element => (
    <RoomProvider room={primaryRoom()}>{pane(file)}</RoomProvider>
  )
  async function first(): Promise<{ show: (file: string) => Promise<void>; answer: () => Promise<void> }> {
    disk.set(B, B_TEXT)
    const view = render(inRoom(FILE))
    await screen.findByTestId('fake-editor')
    await settle()
    type(MINE)
    await settle()
    let go = (): void => {}
    slow = new Promise((r) => (go = r))
    return {
      show: async (file) => {
        view.rerender(inRoom(file))
        await settle()
      },
      answer: async () => {
        await act(async () => go())
        slow = null
        await settle()
      },
    }
  }

  it('guard: the waiting save still goes to the file it was asked for, never to the one shown now', async () => {
    const { show, answer } = await first()
    await cmdS()
    fireEvent.keyDown(editor(), { key: 's', metaKey: true })
    type(`${MINE}more\n`)
    fireEvent.keyDown(editor(), { key: 's', metaKey: true })
    await settle()
    await show(B)
    await answer()
    expect([disk.get(FILE), disk.get(B)]).toEqual([`${MINE}more\n`, B_TEXT])
    expect(sent.every((w) => w.path === FILE)).toBe(true)
  })

  it('guard: a save that lands late moves nothing in the file shown now, whose unsaved text stays unsaved', async () => {
    const { show, answer } = await first()
    await cmdS()
    type(MINE)
    await answer()
    expect(modified()).toBe(false)
    let go = (): void => {}
    slow = new Promise((r) => (go = r))
    type(`${MINE}two\n`)
    await cmdS()
    // Saved, as far as the text goes: only the answer is out.
    await show(B)
    await act(async () => go())
    slow = null
    await settle()
    expect(disk.get(FILE)).toBe(`${MINE}two\n`)
    // Unsaved text in the file shown now stays unsaved, the same words or not.
    expect({ disk: disk.get(B), editor: editor().value, modified: modified(), bar: bar() }).toEqual({ disk: B_TEXT, editor: `${MINE}two\n`, modified: true, bar: '' })
  })

  it('guard: a copy or a reload that answers late says nothing in the file shown now', async () => {
    const { show, answer } = await first()
    slow = null
    disk.set(FILE, THEIRS)
    await cmdS()
    let go = (): void => {}
    slow = new Promise((r) => (go = r))
    await press('Save a copy')
    await show(B)
    await act(async () => go())
    await answer()
    expect(disk.get('/ws/a (copy).txt')).toBe(MINE)
    expect(bar()).toBe('')
  })

  it('guard: unsaved text still in the pane is never written over the file shown now', async () => {
    const { show } = await first()
    slow = null
    await show(B)
    if (editor().value !== B_TEXT) await cmdS()
    expect(disk.get(B)).toBe(B_TEXT)
  })
})

describe('a save that gets no answer', () => {
  it('guard: it is given up, says so, and the next one goes out', async () => {
    await open()
    type(MINE)
    silent = 'lost'
    await cmdS()
    expect(bar()).toContain('Couldn’t save a.txt: the server didn’t answer.')
    expect({ disk: disk.get(FILE), modified: modified() }).toEqual({ disk: READ, modified: true })
    silent = null
    await press('Retry')
    expect({ disk: disk.get(FILE), bar: bar(), modified: modified() }).toEqual({ disk: MINE, bar: '', modified: false })
  })

  for (const more of ['', 'typed since\n'])
    it(`guard: it had landed: the next save${more ? ', with more typed,' : ''} takes it as its own, with no question`, async () => {
      await open()
      type(MINE)
      silent = 'landed'
      await cmdS()
      expect(disk.get(FILE)).toBe(MINE)
      silent = null
      if (more) type(MINE + more)
      await cmdS()
      expect({ disk: disk.get(FILE), bar: bar(), modified: modified() }).toEqual({ disk: MINE + more, bar: '', modified: false })
    })

  it('guard: it had landed, then another save came: that one is never written over', async () => {
    await open()
    type(MINE)
    silent = 'landed'
    await cmdS()
    silent = null
    disk.set(FILE, THEIRS)
    await cmdS()
    expect(disk.get(FILE)).toBe(THEIRS)
    expect(bar()).toContain('was changed while you had unsaved text.')
  })

  for (const how of ['landed', 'lost'] as const)
    it(`guard: the tab closed after it (${how}): the text is written, with no word of a conflict`, async () => {
      const { unmount } = await open()
      type(MINE)
      silent = how
      await cmdS()
      silent = null
      type(`${MINE}more\n`)
      await settle()
      unmount()
      await settle(80)
      expect(disk.get(FILE)).toBe(`${MINE}more\n`)
      expect(useToastStore.getState().toasts).toEqual([])
    })

  it('guard: the tab closed while no answer comes at all: the text is kept on this computer, and it says so', async () => {
    const { unmount } = await open()
    type(MINE)
    silent = 'lost'
    fireEvent.keyDown(editor(), { key: 's', metaKey: true })
    await settle(0)
    unmount()
    await settle(120)
    expect((await getDraft(OWN_DRAFTS, FILE))?.text).toBe(MINE)
    expect(useToastStore.getState().toasts).toHaveLength(1)
  })
})

describe('the window switches servers while saves wait', () => {
  const other = { id: 'b', label: 'Box B', hostname: 'b.example.k2.dev', port: 443, secure: true, username: 'alice', token: 't', remember: false, lastConnectedAt: null }
  afterEach(() => act(() => useConnectHostStore.setState({ activeHost: 'local', hosts: [] } as never)))

  it('guard: a waiting save never goes to the new server', async () => {
    await open()
    type(MINE)
    let go = (): void => {}
    slow = new Promise((r) => (go = r))
    await cmdS()
    type(`${MINE}more\n`)
    await cmdS()
    expect(sent).toHaveLength(1)
    act(() => useConnectHostStore.setState({ activeHost: other, hosts: [other] } as never))
    await act(async () => go())
    slow = null
    await settle()
    expect(sent).toHaveLength(1)
  })
})

describe('a page without a secure connection (no crypto.subtle)', () => {
  it('guard: ⌘S saves there too, and is checked there too', async () => {
    const real = globalThis.crypto
    vi.stubGlobal('crypto', { randomUUID: () => real.randomUUID(), getRandomValues: (a: Uint8Array<ArrayBuffer>) => real.getRandomValues(a) })
    try {
      const want = createHash('sha256').update(READ).digest('hex')
      daemonCliPost.mockImplementation(async (_scope: unknown, _route: string, body: { path: string; content: string; expect?: string }) => {
        sent.push(body)
        if (body.expect !== createHash('sha256').update(disk.get(body.path)!).digest('hex')) throw new DaemonHttpError('conflict', 409, 'file_changed', null, { error: 'conflict', code: 'file_changed', current: { sha256: 'x', content: disk.get(body.path) } })
        disk.set(body.path, body.content)
        return {}
      })
      await open()
      type(MINE)
      await cmdS()
      expect(sent[0]?.expect).toBe(want)
      expect({ disk: disk.get(FILE), modified: modified(), bar: bar() }).toEqual({ disk: MINE, modified: false, bar: '' })
      type(`${MINE}more\n`)
      disk.set(FILE, THEIRS)
      await cmdS()
      expect(disk.get(FILE)).toBe(THEIRS)
      expect(bar()).toContain('was changed while you had unsaved text.')
    } finally {
      vi.unstubAllGlobals()
    }
  })
})

describe('leaving the usual viewer with unsaved text', () => {
  const draft = async (path: string): Promise<string | undefined> => (await getDraft(OWN_DRAFTS, path))?.text
  let HOST = ''
  beforeEach(() => {
    HOST = primaryScope().hostKey
  })

  for (const file of ['/ws/a.txt', '/ws/a.ts', '/ws/a.md'])
    it(`guard: ${file}: another save landed: leaving never writes over it; the text is kept on this computer`, async () => {
      disk.set(file, READ)
      const { unmount } = await open(file)
      type(MINE)
      await settle()
      disk.set(file, THEIRS)
      unmount()
      await settle(80)
      expect({ disk: disk.get(file), draft: await draft(file), told: useToastStore.getState().toasts.length }).toEqual({ disk: THEIRS, draft: MINE, told: 1 })
      expect(sent.every((w) => w.expect !== undefined)).toBe(true)
    })

  it('guard: left after a refused ⌘S: the same', async () => {
    const { unmount } = await open()
    type(MINE)
    disk.set(FILE, THEIRS)
    await cmdS()
    unmount()
    await settle(80)
    expect({ disk: disk.get(FILE), draft: await draft(FILE) }).toEqual({ disk: THEIRS, draft: MINE })
  })

  it('guard: the window switched servers: nothing goes to the new one, and the text is kept for the old one', async () => {
    const { unmount } = await open()
    type(MINE)
    await settle()
    const other = { id: 'b', label: 'Box B', hostname: 'b.example.k2.dev', port: 443, secure: true, username: 'alice', token: 't', remember: false, lastConnectedAt: null }
    act(() => useConnectHostStore.setState({ activeHost: other, hosts: [other] } as never))
    unmount()
    await settle(80)
    expect(primaryScope().hostKey).not.toBe(HOST)
    expect(sent).toEqual([])
    expect({ draft: await draft(FILE), told: useToastStore.getState().toasts.length }).toEqual({ draft: MINE, told: 1 })
    act(() => useConnectHostStore.setState({ activeHost: 'local', hosts: [] } as never))
  })
})
