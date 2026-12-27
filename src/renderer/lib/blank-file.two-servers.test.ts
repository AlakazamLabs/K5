// @vitest-environment jsdom
// Making a blank file while the window switches servers, through the real
// request layer: every request goes to the server of the press.

import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => (cmd === 'daemon_ws_url' ? { state: 'available', port: 50123, token: 'local-tok' } : null)),
}))

import { __resetServerScopesForTests, primaryScope } from '@/kessel/server-scope'
import { invalidateDaemonWs } from '@/kessel/daemon-ws'
import { __resetConnectHostStoreForTests, useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import type { Room } from '@/stores/room'
import { daemonCliPost } from './daemon-cli'
import { BLANK_FILE_TIMEOUT_MS, makeBlankFile } from './blank-file'
import { docKind } from './doc-kinds'

const server = (id: string): ConnectHost => ({ id, label: `Box ${id.toUpperCase()}`, hostname: `${id}.example.k2.dev`, port: 443, secure: true, token: `tok-${id}`, remember: false, lastConnectedAt: null })
const [A, B] = [server('a'), server('b')]
const opened = vi.fn()
const room = { scope: primaryScope(), roomId: () => 'room', tabs: { getState: () => ({ tabs: [], extraGroups: [], openFileAsTab: opened }), subscribe: () => () => {}, room: { isDisposed: () => false, onDisposed: () => () => {} } } } as unknown as Room
const BYTES = new Uint8Array([0x50, 0x4b, 0x03, 0x04])

let sent: string[]
/** Runs as the server gets a request, before it answers. */
let onRequest: (route: string) => void
let answers: boolean

beforeEach(() => {
  __resetConnectHostStoreForTests()
  __resetServerScopesForTests()
  invalidateDaemonWs()
  useConnectHostStore.getState().addHost(A)
  useConnectHostStore.getState().addHost(B)
  useConnectHostStore.setState({ activeHost: A })
  sent = []
  onRequest = () => {}
  answers = true
  opened.mockReset()
  vi.stubGlobal('fetch', vi.fn((url: string, init?: RequestInit) => {
    const u = new URL(url)
    const route = u.pathname.replace('/cli/', '')
    sent.push(`${u.hostname.split('.')[0]} ${route}`)
    onRequest(route)
    if (!answers) return new Promise((_, reject) => init?.signal?.addEventListener('abort', () => reject(init.signal!.reason)))
    const name = route === 'board/file/create' ? 'Untitled.k5board' : 'Untitled.pptx'
    const text = JSON.stringify({ path: `/ws/${name}`, name })
    return Promise.resolve({ ok: true, status: 200, url, text: async () => text } as unknown as Response)
  }))
})

const make = (id: string): ReturnType<typeof makeBlankFile> => makeBlankFile(room, docKind(id)!, { dir: '/ws', group: 0 }, { readBinaryTemplate: async () => BYTES })
const toB = (): void => useConnectHostStore.setState({ activeHost: B })

describe('a blank file and two servers', () => {
  it('guard: switched between the free name and the upload: nothing is written on either', async () => {
    onRequest = (route) => void (route === 'fs/untitled-name' && toB())
    expect(await make('pptx')).toMatchObject({ ok: false, step: 'moved' })
    expect(sent).toEqual(['a fs/untitled-name'])
    expect(opened).not.toHaveBeenCalled()
  })

  for (const [id, route, name] of [['pptx', 'fs/upload-binary', 'Untitled.pptx'], ['board', 'board/file/create', 'Untitled.k5board']])
    it(`guard: ${id}: switched while it is written: it is on the first server, and that is said`, async () => {
      onRequest = (r) => void (r === route && toB())
      expect(await make(id)).toEqual({ ok: true, path: `/ws/${name}`, told: `Made /ws/${name} on Box A.` })
      expect(sent).toEqual(['a fs/untitled-name', `a ${route}`])
      expect(opened).not.toHaveBeenCalled()
    })

  it('guard: somebody else signs in on the same server between the free name and the upload: nothing is written', async () => {
    onRequest = (route) => void (route === 'fs/untitled-name' && useConnectHostStore.setState({ hosts: [{ ...A, username: 'sam', token: 'tok-sam' }, B], activeHost: { ...A, username: 'sam', token: 'tok-sam' } }))
    expect(await make('pptx')).toEqual({ ok: false, step: 'moved', message: 'Stopped before making a new slide deck: the sign-in here has changed.' })
    expect(sent).toEqual(['a fs/untitled-name'])
  })

  it('guard: the upload given up in the line: nothing went out, so nothing is looked for', async () => {
    vi.useFakeTimers()
    try {
      let held: Array<Promise<unknown>> = []
      onRequest = (route) => {
        if (route !== 'fs/untitled-name') return
        // Its answer is on the way; every place is taken before the upload.
        queueMicrotask(() => {
          answers = false
          held = Array.from({ length: 8 }, () => daemonCliPost(primaryScope(), 'fs/other', {}, { timeoutMs: BLANK_FILE_TIMEOUT_MS + 5_000 }).catch(() => {}))
        })
      }
      const out = make('pptx')
      await vi.advanceTimersByTimeAsync(BLANK_FILE_TIMEOUT_MS)
      expect(await out).toEqual({ ok: false, step: 'upload', message: 'Couldn’t write a new slide deck to /ws: the server didn’t answer.' })
      await vi.advanceTimersByTimeAsync(60_000)
      await Promise.all(held)
      expect(sent.filter((s) => !s.includes('fs/other'))).toEqual(['a fs/untitled-name'])
    } finally {
      vi.useRealTimers()
    }
  })

  it('guard: a caller’s own time limit and its giving up both count', async () => {
    answers = false
    const give = new AbortController()
    const why = new Error('given up')
    const out = daemonCliPost(primaryScope(), 'fs/other', {}, { timeoutMs: 60_000, signal: give.signal })
    await vi.waitFor(() => expect(sent).toHaveLength(1))
    give.abort(why)
    await expect(out).rejects.toBe(why)
  })

  it('guard: given up while it waits for its turn: it never goes out', async () => {
    vi.useFakeTimers()
    try {
      answers = false
      // Every place in the line to this server is taken.
      const held = Array.from({ length: 8 }, () => daemonCliPost(primaryScope(), 'fs/other', {}, { timeoutMs: BLANK_FILE_TIMEOUT_MS + 5_000 }).catch(() => {}))
      await vi.advanceTimersByTimeAsync(0)
      const out = make('pptx')
      await vi.advanceTimersByTimeAsync(BLANK_FILE_TIMEOUT_MS)
      expect(await out).toMatchObject({ ok: false, step: 'name' })
      await vi.advanceTimersByTimeAsync(60_000)
      await Promise.all(held)
      expect(sent.filter((s) => s.includes('untitled') || s.includes('upload'))).toEqual([])
    } finally {
      vi.useRealTimers()
    }
  })
})
