// A binary template's bytes come from the app's own bundled file, checked
// against the pinned size and sha256 before anything is uploaded: a host
// that answers a missing file with its index page and a 200 uploads nothing.

import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ posts: [] as Array<{ route: string; body: Record<string, unknown> }> }))

vi.mock('@/lib/daemon-cli', () => ({
  daemonCliPost: vi.fn(async (_scope: unknown, route: string, body: Record<string, unknown>) => {
    h.posts.push({ route, body })
    if (route === 'fs/untitled-name') return { path: `${body.dir}/Untitled.${body.ext}`, name: `Untitled.${body.ext}` }
    if (route === 'fs/upload-binary') return { path: `${body.dir}/${body.filename}` }
    throw new Error(`unexpected ${route}`)
  }),
}))
vi.mock('@/lib/remote-mac-tmp', () => ({ isRemoteMacTmpPath: () => false }))

import type { Room } from '@/stores/room'
import { makeBlankFile } from './blank-file'
import { DOC_KINDS } from './doc-kinds'
import { readTemplateBytes, TEMPLATE_PINS } from './template-bytes'

const onDisk = (name: string): Buffer => readFileSync(resolve(__dirname, 'templates', name))
const room = (): Room =>
  ({ scope: { id: 'host:box', isRemote: false }, roomId: () => null, tabs: { getState: () => ({ setActiveGroup: () => {}, openFileAsTab: () => ({ ok: true }) }), subscribe: () => () => {}, room: { isDisposed: () => false, onDisposed: () => () => {} } } }) as unknown as Room
const binaryKind = DOC_KINDS.find((k) => k.make !== null && 'binaryTemplate' in k.make)!
const binaryName = (binaryKind.make as { binaryTemplate: string }).binaryTemplate
const MISSING = `Couldn’t make ${binaryKind.phrase}: its blank file is missing or damaged in this copy of the app.`

let fetchMock: ReturnType<typeof vi.fn>

beforeEach(() => {
  h.posts = []
  fetchMock = vi.fn()
  vi.stubGlobal('fetch', fetchMock)
})

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('template bytes', () => {
  it('guard: the pins are the files on disk', () => {
    for (const [name, pin] of Object.entries(TEMPLATE_PINS)) {
      const bytes = onDisk(name)
      expect(bytes.length, name).toBe(pin.size)
      expect(createHash('sha256').update(bytes).digest('hex'), name).toBe(pin.sha256)
    }
  })

  it('guard: the real bytes from the app’s own file go to upload-binary exactly', async () => {
    const real = onDisk(binaryName)
    fetchMock.mockResolvedValue(new Response(new Uint8Array(real), { status: 200 }))
    const out = await makeBlankFile(room(), binaryKind, { dir: '/ws', group: 0 })
    expect(out.ok).toBe(true)
    // The URL is the bundled file's own, from its `?url` import.
    expect(String(fetchMock.mock.calls[0][0])).toContain(`templates/${binaryName}`)
    const upload = h.posts.find((p) => p.route === 'fs/upload-binary')!
    expect(Buffer.from(String(upload.body.base64), 'base64').equals(real)).toBe(true)
  })

  it('guard: an index page with a 200 is refused: nothing uploaded, the plain sentence', async () => {
    fetchMock.mockResolvedValue(new Response('<!doctype html><html><body>app</body></html>', { status: 200, headers: { 'content-type': 'text/html' } }))
    expect(await makeBlankFile(room(), binaryKind, { dir: '/ws', group: 0 })).toEqual({ ok: false, step: 'template-missing', message: MISSING })
    expect(h.posts).toEqual([])
  })

  it('guard: the right length but other bytes is refused too', async () => {
    fetchMock.mockResolvedValue(new Response(new Uint8Array(TEMPLATE_PINS[binaryName].size), { status: 200 }))
    expect(await readTemplateBytes(binaryName)).toBeNull()
  })

  it('guard: a refused read uploads nothing', async () => {
    fetchMock.mockResolvedValue(new Response('gone', { status: 404 }))
    expect(await makeBlankFile(room(), binaryKind, { dir: '/ws', group: 0 })).toEqual({ ok: false, step: 'template-missing', message: MISSING })
    expect(h.posts).toEqual([])
  })

  it('guard: a read that throws uploads nothing', async () => {
    fetchMock.mockRejectedValue(new TypeError('Failed to fetch'))
    expect(await makeBlankFile(room(), binaryKind, { dir: '/ws', group: 0 })).toEqual({ ok: false, step: 'template-missing', message: MISSING })
    expect(h.posts).toEqual([])
  })

  it('guard: without crypto.subtle (a plain-http page) an index page with a 200 is still refused by length and first bytes', async () => {
    vi.stubGlobal('crypto', {})
    const size = TEMPLATE_PINS[binaryName].size
    const page = new TextEncoder().encode('<!doctype html>'.padEnd(size, ' '))
    expect(page.length).toBe(size)
    fetchMock.mockResolvedValue(new Response(page, { status: 200 }))
    expect(await readTemplateBytes(binaryName)).toBeNull()
  })

  it('guard: without crypto.subtle a cut-short file (zip start intact) is refused by its length', async () => {
    vi.stubGlobal('crypto', {})
    fetchMock.mockResolvedValue(new Response(new Uint8Array(onDisk(binaryName).subarray(0, 100)), { status: 200 }))
    expect(await readTemplateBytes(binaryName)).toBeNull()
  })

  it('guard: without crypto.subtle the real bytes still pass', async () => {
    vi.stubGlobal('crypto', {})
    const real = onDisk(binaryName)
    fetchMock.mockResolvedValue(new Response(new Uint8Array(real), { status: 200 }))
    const got = await readTemplateBytes(binaryName)
    expect(got && Buffer.from(got).equals(real)).toBe(true)
  })

  it('guard: one byte changed (same length, zip start intact) is refused where sha256 can be checked', async () => {
    expect(globalThis.crypto?.subtle).toBeTruthy()
    const bent = new Uint8Array(onDisk(binaryName))
    bent[bent.length - 1] ^= 0xff
    expect(Array.from(bent.subarray(0, 4))).toEqual([0x50, 0x4b, 0x03, 0x04])
    fetchMock.mockResolvedValue(new Response(bent, { status: 200 }))
    expect(await readTemplateBytes(binaryName)).toBeNull()
  })

  it('reads only bundled, pinned templates by name', async () => {
    expect(await readTemplateBytes('not-here.bin')).toBeNull()
    expect(fetchMock).not.toHaveBeenCalled()
  })
})
