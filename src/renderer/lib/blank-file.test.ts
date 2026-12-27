// @vitest-environment jsdom
// Making a blank file: the right route for each kind, the file opened as a
// tab, and each step's own plain sentence when it fails.

import { beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  posts: [] as Array<{ route: string; body: Record<string, unknown> }>,
  fail: {} as Record<string, Error>,
}))

vi.mock('@/lib/daemon-cli', () => ({
  daemonCliPost: vi.fn(async (_scope: unknown, route: string, body: Record<string, unknown>) => {
    h.posts.push({ route, body })
    if (h.fail[route]) throw h.fail[route]
    if (route === 'fs/create-untitled') return { path: `${body.dir}/Untitled.${body.ext}`, name: `Untitled.${body.ext}` }
    if (route === 'fs/untitled-name') return { path: `${body.dir}/Untitled.${body.ext}`, name: `Untitled.${body.ext}` }
    if (route === 'fs/upload-binary') return { path: `${body.dir}/${body.filename}` }
    if (route === 'board/file/create') return { path: `${body.dir}/Untitled.k5board`, name: 'Untitled.k5board' }
    throw new Error(`unexpected ${route}`)
  }),
}))

// The window's host is remote here: a Mac temporary folder isn't the server's.
vi.mock('@/lib/remote-mac-tmp', () => ({ isRemoteMacTmpPath: (p: string) => p.startsWith('/var/folders/') }))

import type { Room } from '@/stores/room'
import { PRODUCT_NAME } from '@/lib/brand'
import { makeBlankFile, readTextTemplate } from './blank-file'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { DOC_KINDS, docKind, type DocKind } from './doc-kinds'


let opened: string[]
let openFails: Error | null

function room(remote = false): Room {
  const state = {
    setActiveGroup: vi.fn(),
    openFileAsTab: vi.fn((p: string) => {
      if (openFails) throw openFails
      opened.push(p)
      return { ok: true }
    }),
  }
  return { scope: { id: 'primary', isRemote: remote }, tabs: { getState: () => state } } as unknown as Room
}

const kind = (id: string, kinds: readonly DocKind[] = DOC_KINDS): DocKind => docKind(id, kinds)!
const BYTES = new Uint8Array([0x50, 0x4b, 0x03, 0x04])

beforeEach(() => {
  h.posts = []
  h.fail = {}
  opened = []
  openFails = null
})

describe('makeBlankFile', () => {
  it('a text kind: one create that never overwrites, then the file opens in the column', async () => {
    const r = room()
    const out = await makeBlankFile(r, kind('markdown'), { dir: '/ws', group: 1, taken: ['Untitled.md'] })
    expect(out).toEqual({ ok: true, path: '/ws/Untitled.md' })
    expect(h.posts).toEqual([{ route: 'fs/create-untitled', body: { dir: '/ws', ext: 'md', prefer: 'Untitled.md', taken: ['Untitled.md'], content: '' } }])
    expect(r.tabs.getState().setActiveGroup).toHaveBeenCalledWith(1)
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
    expect(h.posts.map((p) => [p.route, p.body.ext])).toEqual([['fs/create-untitled', 'dxf']])
    const sent = Buffer.from(String(h.posts[0].body.content), 'utf8')
    expect(sent.equals(file)).toBe(true)
    expect(String(h.posts[0].body.content).split('\r\n')).toHaveLength(1025)
  })

  it('guard: the text template reader gives the exact file, line endings kept', async () => {
    const dxf = readFileSync(resolve(__dirname, 'templates/text/blank.dxf'))
    const text = await readTextTemplate('blank.dxf')
    expect(text).not.toBeNull()
    expect(Buffer.from(text!, 'utf8').equals(dxf)).toBe(true)
    expect(await readTextTemplate('not-here.dxf')).toBeNull()
  })

  it('a board: the daemon makes the whole file', async () => {
    const out = await makeBlankFile(room(), kind('board'), { dir: '/ws', group: 0 })
    expect(out).toEqual({ ok: true, path: '/ws/Untitled.k5board' })
    expect(h.posts).toEqual([{ route: 'board/file/create', body: { dir: '/ws' } }])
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
      'a new text file', 'a new table', 'a new web page', 'a new code file', 'a new data file',
      'a new document', 'a new board', 'a new CAD drawing', 'a new slide deck',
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
