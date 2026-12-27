// @vitest-environment jsdom
// Making a blank file: the right route for each kind, the file opened as a
// tab, and each step's own plain sentence when it fails.

import { beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  posts: [] as Array<{ route: string; body: Record<string, unknown> }>,
  fail: {} as Record<string, Error>,
  hang: false,
  /** These routes fail before anything goes out. */
  unsent: [] as string[],
  /** These routes wait (sent or not, as `unsent` says) until given up. */
  waitOn: [] as string[],
  /** This route goes out, its connection is lost, and the sign-in changes
   *  before the retry: the request layer asks `mayTry` as it would. */
  lostThenSignIn: '' as string,
  /** Runs once the server has done this request, before its answer arrives. */
  then: {} as Record<string, () => void>,
  /** Free names the server answers, in turn. */
  names: [] as string[],
  scopes: [] as string[],
  opts: [] as unknown[],
}))

vi.mock('@/lib/daemon-cli', async (orig) => ({
  CliTimeoutError: (await orig<typeof import('@/lib/daemon-cli')>()).CliTimeoutError,
  daemonCliPost: vi.fn(async (scope: { id: string }, route: string, body: Record<string, unknown>, opts?: unknown) => {
    h.posts.push({ route, body })
    h.scopes.push(scope.id)
    h.opts.push(opts)
    if (!h.unsent.includes(route)) (opts as { onSent?: () => void } | undefined)?.onSent?.()
    h.then[route]?.()
    if (route === h.lostThenSignIn) {
      at.login = 'bob'
      const mayTry = (opts as { mayTry?: () => boolean } | undefined)?.mayTry
      if (mayTry && !mayTry()) throw Object.assign(new Error(`no further try (${route})`), { name: 'NoMoreTries' })
      return { path: `${body.dir}/Untitled.${body.ext}`, name: `Untitled.${body.ext}` }
    }
    if (h.waitOn.includes(route)) {
      const signal = (opts as { signal?: AbortSignal } | undefined)?.signal
      return new Promise((_ok, no) => signal?.addEventListener('abort', () => no(signal.reason)))
    }
    if (h.hang) return new Promise(() => {})
    if (h.fail[route]) throw h.fail[route]
    if (route === 'fs/create-untitled') return { path: `${body.dir}/Untitled.${body.ext}`, name: `Untitled.${body.ext}` }
    if (route === 'fs/untitled-name') {
      const name = h.names.shift() ?? `Untitled.${body.ext}`
      return { path: `${body.dir}/${name}`, name }
    }
    if (route === 'fs/upload-binary') return { path: `${body.dir}/${body.filename}` }
    if (route === 'board/file/create') return { path: `${body.dir}/Untitled.k5board`, name: 'Untitled.k5board' }
    throw new Error(`unexpected ${route}`)
  }),
}))

import type { Room } from '@/stores/room'
import { PRODUCT_NAME } from '@/lib/brand'
import { BLANK_FILE_TIMEOUT_MS, makeBlankFile, readTextTemplate } from './blank-file'
import { takePress } from './press'
import { createRoomDisposal } from '@/stores/tabs-room-disposed'
import { TEMPLATE_PINS } from './template-bytes'
import { CliTimeoutError } from '@/lib/daemon-cli'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { DOC_KINDS, docKind, type DocKind } from './doc-kinds'


let opened: string[]
/** Where the window is. */
let at: { server: string; room: string; login?: string; closed?: boolean }
let openFails: Error | null

function room(remote = false): Room {
  const state = {
    tabs: [],
    extraGroups: [],
    setActiveGroup: vi.fn(),
    openFileAsTab: vi.fn((p: string, _opts?: unknown) => {
      if (openFails) throw openFails
      opened.push(p)
      return { ok: true }
    }),
  }
  return {
    scope: { id: 'host:box', isPrimary: false, hostKey: 'box', label: 'Box A', isRemote: remote, get connectionKey() { return at.server }, connectHost: () => ({ id: 'box', hostname: 'box', port: 1, token: 't', username: at.login ?? 'alice' }) },
    roomId: () => at.room,
    tabs: { getState: () => state, subscribe: () => () => {}, room: { isDisposed: () => at.closed === true, onDisposed: () => () => {} } },
  } as unknown as Room
}

const kind = (id: string, kinds: readonly DocKind[] = DOC_KINDS): DocKind => docKind(id, kinds)!
const BYTES = new Uint8Array([0x50, 0x4b, 0x03, 0x04])

beforeEach(() => {
  h.posts = []
  h.opts = []
  h.fail = {}
  h.then = {}
  h.unsent = []
  h.waitOn = []
  h.lostThenSignIn = ''
  h.names = []
  h.scopes = []
  at = { server: 'a', room: 'a|p:w' }
  opened = []
  openFails = null
})

describe('makeBlankFile', () => {
  it('a text kind: a free name, one create that never overwrites, then the file opens in the column', async () => {
    const r = room()
    const out = await makeBlankFile(r, kind('markdown'), { dir: '/ws', group: 1, taken: ['Untitled.md'] })
    expect(out).toEqual({ ok: true, path: '/ws/Untitled.md' })
    expect(h.posts).toEqual([
      { route: 'fs/untitled-name', body: { dir: '/ws', ext: 'md', taken: ['Untitled.md'] } },
      { route: 'fs/create-untitled', body: { dir: '/ws', ext: 'md', prefer: 'Untitled.md', taken: ['Untitled.md'], content: '' } },
    ])
    // The store picks the column: it keeps a pinned Chat on screen.
    expect(r.tabs.getState().openFileAsTab).toHaveBeenCalledWith('/ws/Untitled.md', { group: 1 })
    expect(r.tabs.getState().setActiveGroup).not.toHaveBeenCalled()
    expect(opened).toEqual(['/ws/Untitled.md'])
  })

  it('a template kind: its bytes, a free name, then the upload', async () => {
    const out = await makeBlankFile(room(), kind('pptx'), { dir: '/ws', group: 0 }, { readBinaryTemplate: async () => BYTES })
    expect(out).toEqual({ ok: true, path: '/ws/Untitled.pptx' })
    expect(h.posts.map((p) => p.route)).toEqual(['fs/untitled-name', 'fs/upload-binary'])
    expect(h.posts[1].body).toEqual({ dir: '/ws', filename: 'Untitled.pptx', base64: btoa(String.fromCharCode(...BYTES)) })
    expect(opened).toEqual(['/ws/Untitled.pptx'])
  })

  it('guard: a blank CAD drawing sends the template byte for byte, CRLF kept, through create-untitled with ext dxf', async () => {
    const file = readFileSync(resolve(__dirname, 'templates/text/blank.dxf'))
    const out = await makeBlankFile(room(), kind('dxf'), { dir: '/ws', group: 0 })
    expect(out).toEqual({ ok: true, path: '/ws/Untitled.dxf' })
    expect(h.posts.map((p) => [p.route, p.body.ext])).toEqual([['fs/untitled-name', 'dxf'], ['fs/create-untitled', 'dxf']])
    const sent = Buffer.from(String(h.posts[1].body.content), 'utf8')
    expect(sent.equals(file)).toBe(true)
    expect(String(h.posts[1].body.content).split('\r\n')).toHaveLength(1025)
  })

  it('guard: the text template reader gives the exact file, line endings kept', async () => {
    const dxf = readFileSync(resolve(__dirname, 'templates/text/blank.dxf'))
    const text = await readTextTemplate('blank.dxf')
    expect(text).not.toBeNull()
    expect(Buffer.from(text!, 'utf8').equals(dxf)).toBe(true)
    expect(await readTextTemplate('not-here.dxf')).toBeNull()
  })

  it('guard: a text template that isn’t its pinned file is none', async () => {
    const pin = TEMPLATE_PINS['text/blank.dxf']
    const was = { ...pin }
    try {
      Object.assign(pin, { sha256: '0'.repeat(64) })
      expect(await readTextTemplate('blank.dxf')).toBeNull()
      Object.assign(pin, was, { size: was.size + 1 })
      expect(await readTextTemplate('blank.dxf')).toBeNull()
    } finally {
      Object.assign(pin, was)
    }
  })

  it('a Code type makes that type; an extension the kind lacks falls back to its first', async () => {
    await makeBlankFile(room(), kind('code'), { dir: '/ws', group: 0, extension: 'js' })
    await makeBlankFile(room(), kind('code'), { dir: '/ws', group: 0, extension: 'exe' })
    expect(h.posts.map((p) => p.body.ext)).toEqual(['js', 'js', 'py', 'py'])
  })

  it('a board: the daemon makes the whole file', async () => {
    const out = await makeBlankFile(room(), kind('board'), { dir: '/ws', group: 0 })
    expect(out).toEqual({ ok: true, path: '/ws/Untitled.k5board' })
    expect(h.posts.at(-1)).toEqual({ route: 'board/file/create', body: { dir: '/ws' } })
  })

  it('guard: create refused: says so with the reason, opens nothing', async () => {
    h.fail['fs/create-untitled'] = new Error('this folder is read only')
    const out = await makeBlankFile(room(), kind('code'), { dir: '/ws', group: 0 })
    expect(out).toEqual({ ok: false, step: 'create', message: 'Couldn’t make a new code file in /ws: this folder is read only.' })
    expect(opened).toEqual([])
  })

  it('guard: upload refused: says so with the reason, opens nothing', async () => {
    h.fail['fs/upload-binary'] = new Error('disk full.')
    const out = await makeBlankFile(room(), kind('pptx'), { dir: '/ws', group: 0 }, { readBinaryTemplate: async () => BYTES })
    expect(out).toEqual({ ok: false, step: 'upload', message: 'Couldn’t write a new slide deck to /ws: disk full.' })
    expect(opened).toEqual([])
  })

  it('guard: a free name refused: its own sentence', async () => {
    h.fail['fs/untitled-name'] = new Error('no such folder')
    const out = await makeBlankFile(room(), kind('pptx'), { dir: '/gone', group: 0 }, { readBinaryTemplate: async () => BYTES })
    expect(out).toEqual({ ok: false, step: 'name', message: 'Couldn’t find a free name for a new slide deck in /gone: no such folder.' })
  })

  it('guard: open failed: the file was made, and the sentence says where it is', async () => {
    openFails = new Error('the window is closing')
    const out = await makeBlankFile(room(), kind('data'), { dir: '/ws', group: 0 })
    expect(out).toEqual({ ok: false, step: 'open', message: 'Made /ws/Untitled.json, but couldn’t open it: the window is closing.' })
  })

  it('guard: template missing (the shipped CAD drawing until its file lands): no write at all', async () => {
    const out = await makeBlankFile(room(), kind('dxf'), { dir: '/ws', group: 0 }, { readTextTemplate: async () => null })
    expect(out).toEqual({ ok: false, step: 'template-missing', message: 'Couldn’t make a new CAD drawing: its blank file is missing or damaged in this copy of the app.' })
    expect(h.posts).toEqual([])
  })

  it('a kind that can’t be made new says so with its phrase', async () => {
    const plain: DocKind = { ...kind('markdown'), make: null }
    expect(await makeBlankFile(room(), plain, { dir: '/ws', group: 0 })).toEqual({ ok: false, step: 'cannot-make', message: `${PRODUCT_NAME} can’t make a new document here.` })
    expect(h.posts).toEqual([])
  })

  it('every kind has its own phrase, used in its sentences', async () => {
    expect(DOC_KINDS.map((k) => k.phrase)).toEqual([
      'a new document', 'a new text file', 'a new table', 'a new web page', 'a new code file',
      'a new data file', 'a new board', 'a new CAD drawing', 'a new slide deck',
    ])
    h.fail['fs/create-untitled'] = new Error('refused')
    for (const k of DOC_KINDS.filter((x) => x.make && 'content' in x.make)) {
      const out = await makeBlankFile(room(), k, { dir: '/ws', group: 0 })
      expect(out.ok ? '' : out.message).toBe(`Couldn’t make ${k.phrase} in /ws: refused.`)
    }
  })

  it('a remote room’s temporary folder on this computer: refused before any write', async () => {
    const out = await makeBlankFile(room(true), kind('markdown'), { dir: '/var/folders/xy/T/k2', group: 0 })
    expect(out.ok).toBe(false)
    if (!out.ok) expect(out.step).toBe('temporary-folder')
    expect(h.posts).toEqual([])
  })

  it('guard: a server that never answers: after 30 s the create sentence with "the server didn’t answer"', async () => {
    vi.useFakeTimers()
    try {
      h.hang = true
      const out = makeBlankFile(room(), kind('plain'), { dir: '/x', group: 0 })
      await vi.advanceTimersByTimeAsync(BLANK_FILE_TIMEOUT_MS - 1)
      let settled = false
      void out.then(() => (settled = true))
      await Promise.resolve()
      expect(settled).toBe(false)
      await vi.advanceTimersByTimeAsync(1)
      expect(await out).toEqual({ ok: false, step: 'create', message: 'Couldn’t make a new text file in /x: the server didn’t answer.' })
      expect(opened).toEqual([])
      // The request is given up too: nothing goes out later on its own.
      expect((h.opts.at(-1) as { signal: AbortSignal }).signal.aborted).toBe(true)
    } finally {
      h.hang = false
      vi.useRealTimers()
    }
  })

  it('the client’s own timeout says the same', async () => {
    h.fail['fs/create-untitled'] = new CliTimeoutError('fs/create-untitled', BLANK_FILE_TIMEOUT_MS)
    const out = await makeBlankFile(room(), kind('plain'), { dir: '/x', group: 0 })
    expect(out.ok ? '' : out.message).toBe('Couldn’t make a new text file in /x: the server didn’t answer.')
  })

  describe('no answer to the request that makes it', () => {
    const made = [
      ['markdown', 'fs/create-untitled', 'Untitled.md', 'a new document'],
      ['board', 'board/file/create', 'Untitled.k5board', 'a new board'],
      ['pptx', 'fs/upload-binary', 'Untitled.pptx', 'a new slide deck'],
    ] as const
    const go = (id: string): Promise<unknown> => makeBlankFile(room(), kind(id), { dir: '/ws', group: 0 }, { readBinaryTemplate: async () => BYTES })
    for (const [id, route, name, phrase] of made) {
      it(`guard: ${id}: the name is taken now: by this request or by somebody else; it says where to look and opens nothing`, async () => {
        h.fail[route] = new CliTimeoutError(route, BLANK_FILE_TIMEOUT_MS)
        h.names = [name, name.replace('.', '-2.')]
        expect(await go(id)).toEqual({ ok: false, step: 'unknown', message: `The server didn’t answer. It may still have made ${phrase}: look for ${name} in /ws.` })
        expect(opened).toEqual([])
        expect(h.posts.filter((p) => p.route === route)).toHaveLength(1)
      })

      it(`guard: ${id}: nothing went out: it says why, looks for nothing, and somebody else’s file of that name stays theirs`, async () => {
        h.unsent = [route]
        h.fail[route] = new Error('Box A is reconnecting')
        h.names = [name, name.replace('.', '-2.')]
        expect(await go(id)).toMatchObject({ ok: false, message: expect.stringMatching(/: Box A is reconnecting\.$/) })
        expect(h.posts.map((p) => p.route)).toEqual(['fs/untitled-name', route])
        expect(opened).toEqual([])
      })

      it(`guard: ${id}: the name is still free: it wasn’t made`, async () => {
        h.fail[route] = new CliTimeoutError(route, BLANK_FILE_TIMEOUT_MS)
        h.names = [name, name]
        expect(await go(id)).toMatchObject({ ok: false, message: expect.stringMatching(/: the server didn’t answer\.$/) })
        expect(opened).toEqual([])
      })

      it(`guard: ${id}: no answer to that either: it says where it may be`, async () => {
        h.fail[route] = new CliTimeoutError(route, BLANK_FILE_TIMEOUT_MS)
        h.names = [name]
        h.then[route] = () => (h.fail['fs/untitled-name'] = new Error('Failed to fetch'))
        expect(await go(id)).toEqual({ ok: false, step: 'unknown', message: `The server didn’t answer. It may still have made ${phrase}: look for ${name} in /ws.` })
      })
    }
  })

  it('guard: the server answers with an error of its own and the name is taken: its reason, and where to look', async () => {
    h.fail['fs/create-untitled'] = Object.assign(new Error('the disk went away'), { status: 500 })
    h.names = ['Untitled.md', 'Untitled-2.md', 'Untitled.md', 'Untitled.md']
    const go = (): Promise<unknown> => makeBlankFile(room(), kind('markdown'), { dir: '/ws', group: 0 })
    expect(await go()).toEqual({ ok: false, step: 'unknown', message: 'Couldn’t make a new document: the disk went away. It may still be there: look for Untitled.md in /ws.' })
    expect(await go()).toEqual({ ok: false, step: 'create', message: 'Couldn’t make a new document in /ws: the disk went away.' })
    expect(opened).toEqual([])
  })

  it('guard: a board: its server gives names by the folder alone, so its name is asked for that way', async () => {
    await makeBlankFile(room(), kind('board'), { dir: '/ws', group: 0, taken: ['Untitled.k5board'] })
    expect(h.posts[0]).toEqual({ route: 'fs/untitled-name', body: { dir: '/ws', ext: 'k5board', taken: [] } })
  })

  it('guard: no answer, and the window is elsewhere by then: it says on which server to look', async () => {
    h.fail['fs/create-untitled'] = new CliTimeoutError('fs/create-untitled', BLANK_FILE_TIMEOUT_MS)
    h.names = ['Untitled.md', 'Untitled-2.md']
    h.then['fs/create-untitled'] = () => (at = { server: 'b', room: 'b|p:w' })
    expect(await makeBlankFile(room(true), kind('markdown'), { dir: '/ws', group: 0 })).toEqual({
      ok: false,
      step: 'unknown',
      message: 'The server didn’t answer. It may still have made a new document: look for Untitled.md in /ws on Box A.',
    })
  })

  describe('the window goes elsewhere meanwhile', () => {
    const makes = [
      ['markdown', 'fs/create-untitled', '/ws/Untitled.md'],
      ['dxf', 'fs/create-untitled', '/ws/Untitled.dxf'],
      ['pptx', 'fs/upload-binary', '/ws/Untitled.pptx'],
      ['board', 'board/file/create', '/ws/Untitled.k5board'],
    ] as const
    const away = {
      server: () => (at = { server: 'b', room: 'b|p:w' }),
      workspace: () => (at = { ...at, room: 'a|p:other' }),
      login: () => (at = { ...at, login: 'sam' }),
      closed: () => (at = { ...at, closed: true }),
    }
    const why = { server: 'this window went to another server', workspace: 'this window went to another workspace', login: 'the sign-in here has changed', closed: 'its workspace was closed' }
    for (const [where, leave] of Object.entries(away))
      for (const [id, route, path] of makes) {
        it(`guard: ${id}: another ${where} before the file is made: nothing is written, nothing opens`, async () => {
          h.then['fs/untitled-name'] = leave
          const out = await makeBlankFile(room(true), kind(id), { dir: '/ws', group: 0 }, { readBinaryTemplate: async () => BYTES })
          expect(out).toEqual({ ok: false, step: 'moved', message: `Stopped before making ${kind(id).phrase}: ${why[where as keyof typeof why]}.` })
          expect(h.posts.map((p) => p.route)).toEqual(['fs/untitled-name'])
          expect(opened).toEqual([])
        })

        it(`guard: ${id}: another ${where} while it is made: no tab there; it says where the file is`, async () => {
          h.then[route] = leave
          const out = await makeBlankFile(room(true), kind(id), { dir: '/ws', group: 0 }, { readBinaryTemplate: async () => BYTES })
          expect(out).toEqual({ ok: true, path, told: `Made ${path} on Box A.` })
          expect(opened).toEqual([])
        })
      }

    it('guard: no answer, and the sign-in has changed since: nothing more is asked under the new one', async () => {
      h.fail['fs/create-untitled'] = new CliTimeoutError('fs/create-untitled', BLANK_FILE_TIMEOUT_MS)
      h.then['fs/create-untitled'] = away.login
      expect(await makeBlankFile(room(true), kind('markdown'), { dir: '/ws', group: 0 })).toEqual({
        ok: false,
        step: 'unknown',
        message: 'The server didn’t answer. It may still have made a new document: look for Untitled.md in /ws on Box A.',
      })
      expect(h.posts.map((p) => p.route)).toEqual(['fs/untitled-name', 'fs/create-untitled'])
    })

    it('guard: with the press of the click, what changed before this is called counts, and its folder and column', async () => {
      const r = room(true)
      const press = takePress(r, { cwd: '/ws', group: 2 })
      expect(await makeBlankFile(r, kind('markdown'), { press })).toEqual({ ok: true, path: '/ws/Untitled.md' })
      expect(r.tabs.getState().openFileAsTab).toHaveBeenCalledWith('/ws/Untitled.md', { group: 2 })
      h.posts = []
      away.closed()
      expect(await makeBlankFile(r, kind('markdown'), { press })).toEqual({ ok: false, step: 'moved', message: 'Stopped before making a new document: its workspace was closed.' })
      expect(h.posts).toEqual([])
    })

    it('guard: gone before the template is read: no request at all', async () => {
      const out = await makeBlankFile(room(true), kind('pptx'), { dir: '/ws', group: 0 }, { readBinaryTemplate: async () => (away.server(), BYTES) })
      expect(out).toMatchObject({ ok: false, step: 'moved' })
      expect(h.posts).toEqual([])
    })
  })

  it('guard: no folder to put it in: refused before any request', async () => {
    for (const dir of ['', '  ', '~', '~/ws', 'ws'])
      expect(await makeBlankFile(room(), kind('markdown'), { dir, group: 0 })).toEqual({ ok: false, step: 'no-folder', message: 'Couldn’t make a new document: there’s no folder open to put it in.' })
    expect(h.posts).toEqual([])
  })

  it('no sentence ever promises nothing can be lost', async () => {
    const messages: string[] = []
    for (const [route, id] of [['fs/create-untitled', 'markdown'], ['fs/upload-binary', 'pptx'], ['board/file/create', 'board']] as const) {
      h.fail = { [route]: new Error('refused') }
      const out = await makeBlankFile(room(), kind(id), { dir: '/ws', group: 0 }, { readBinaryTemplate: async () => BYTES })
      if (!out.ok) messages.push(out.message)
    }
    expect(messages).toHaveLength(3)
    for (const m of messages) expect(m.toLowerCase()).not.toMatch(/nothing (can|will) be lost|nothing is lost/)
  })
})

describe('a write not sent yet when something changes', () => {
  function closable(): { room: Room; close: () => void } {
    const disposal = createRoomDisposal()
    const base = room()
    const tabs = { ...(base.tabs as unknown as Record<string, unknown>), room: disposal }
    return { room: { ...(base as unknown as Record<string, unknown>), tabs } as unknown as Room, close: () => void disposal.begin() }
  }

  it('guard: waiting its turn when the workspace closes: given up, and the sentence says why', async () => {
    h.unsent = ['fs/create-untitled']
    h.waitOn = ['fs/create-untitled']
    const { room: r, close } = closable()
    const press = takePress(r, { cwd: '/x', group: 0 })
    const out = makeBlankFile(r, kind('plain'), { press })
    await vi.waitFor(() => expect(h.posts.map((p) => p.route)).toContain('fs/create-untitled'))
    close()
    expect(await out).toEqual({ ok: false, step: 'moved', message: 'Stopped before making a new text file: its workspace was closed.' })
    expect((h.opts.at(-1) as { signal: AbortSignal }).signal.aborted).toBe(true)
    expect(opened).toEqual([])
    h.unsent = []
    h.waitOn = []
  })

  it('guard: already sent when the workspace closes: it is left to answer', async () => {
    h.waitOn = ['fs/create-untitled']
    const { room: r, close } = closable()
    const press = takePress(r, { cwd: '/x', group: 0 })
    void makeBlankFile(r, kind('plain'), { press })
    await vi.waitFor(() => expect(h.posts.map((p) => p.route)).toContain('fs/create-untitled'))
    close()
    await Promise.resolve()
    expect((h.opts.at(-1) as { signal: AbortSignal }).signal.aborted).toBe(false)
    h.waitOn = []
  })
})

describe('a write whose connection was lost, and the sign-in changed before the retry', () => {
  it('guard: no second try goes out under the new sign-in, and it says the file may still be there', async () => {
    h.lostThenSignIn = 'fs/create-untitled'
    const r = room(true)
    const press = takePress(r, { cwd: '/x', group: 0 })
    const out = await makeBlankFile(r, kind('plain'), { press })
    expect(h.posts.filter((p) => p.route === 'fs/create-untitled')).toHaveLength(1)
    expect(out).toEqual({ ok: false, step: 'unknown', message: 'The server didn’t answer. It may still have made a new text file: look for Untitled.txt in /x on Box A.' })
    expect(opened).toEqual([])
    h.lostThenSignIn = ''
    at.login = undefined
  })
})

