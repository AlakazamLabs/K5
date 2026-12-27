// @vitest-environment jsdom

// Whether a file opens in the Live editor (0.46.7): the daemon's
// `GET /cli/docs/cores?path=` `file: {core, on, liveView}`, re-asked on
// `doc_cores_changed`; anything else (an older server, an error, a core with
// no live editor) keeps today's view.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, renderHook, waitFor } from '@testing-library/react'

const h = vi.hoisted(() => ({
  file: null as unknown,
  gets: [] as Array<{ route: string; params: unknown }>,
  fail: false,
}))
const events = vi.hoisted(() => ({ handlers: new Set<(e: unknown) => void>() }))
const held = vi.hoisted(() => ({ on: false, go: [] as Array<() => void> }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: async (_scope: unknown, route: string, params: unknown) => {
    h.gets.push({ route, params })
    // A held answer: the file as it was asked, given only when the test lets it go.
    if (held.on) {
      const file = h.file
      return new Promise((r) => held.go.push(() => r({ ok: true, cores: [], file })))
    }
    if (h.fail) throw new Error('offline')
    return { ok: true, cores: [], file: h.file }
  },
}))
vi.mock('@/stores/session-events', async (orig) => ({
  ...(await orig<typeof import('@/stores/session-events')>()),
  onDocCoresChanged: (_scope: unknown, fn: (e: unknown) => void) => {
    events.handlers.add(fn)
    return () => void events.handlers.delete(fn)
  },
}))

import { parseLiveDocCore, stateFor, useLiveDocCore } from './live-doc-core'
import type { ServerScope } from '@/kessel/server-scope'

function scopeWith(features: string[]): ServerScope {
  return { connectionKey: 'k', serverSupports: (f: string) => features.includes(f) } as unknown as ServerScope
}

afterEach(() => {
  h.file = null
  h.gets = []
  h.fail = false
  events.handlers.clear()
})

describe('parseLiveDocCore', () => {
  it('reads file {core, on, liveView} and refuses anything else', () => {
    expect(parseLiveDocCore({ file: { core: 'markdown', on: true, liveView: true } })).toEqual({ core: 'markdown', on: true, liveView: true })
    expect(() => parseLiveDocCore({ cores: [] })).toThrow(/no `file`/)
    expect(() => parseLiveDocCore({ file: { core: 'markdown', on: 'yes', liveView: true } })).toThrow(/core, on, liveView/)
  })
})

describe('a kind of file turned off while its core is on', () => {
  const kinds = [
    ['/w/notes.md', { core: 'markdown', liveView: true }, { status: 'live', core: 'markdown' }],
    ['/w/poster.psd', { core: 'any-file', liveView: false }, { status: 'any-file' }],
    ['/w/talk.pptx', { core: 'slides', liveView: false }, { status: 'deck' }],
    ['/w/cut.otio', { core: 'timeline', liveView: false }, { status: 'timeline' }],
    ['/w/room.blend', { core: 'blend', liveView: false }, { status: 'scene' }],
  ] as const
  for (const [path, file, live] of kinds)
    it(`guard: ${path}: the server's opensMultiplayer decides; without it, the core alone, as before`, () => {
      const at = (over: Record<string, unknown>): unknown => stateFor(parseLiveDocCore({ file: { ...file, on: true, ...over } }))
      expect([at({ opensMultiplayer: false }), at({ opensMultiplayer: true }), at({})]).toEqual([{ status: 'off' }, live, live])
      expect(at({ on: false, opensMultiplayer: false })).toEqual({ status: 'off' })
    })

  it('guard: opened with its kind off: the usual way', async () => {
    h.file = { core: 'markdown', on: true, liveView: true, opensMultiplayer: false }
    const scope = scopeWith(['docs-cores-v1'])
    const { result } = renderHook(() => useLiveDocCore(scope, '/w/notes.md'))
    await waitFor(() => expect(result.current).toEqual({ status: 'off' }))
  })

  it('guard: its kind turned on while it is open: live, as with a core', async () => {
    h.file = { core: 'markdown', on: true, liveView: true, opensMultiplayer: false }
    const scope = scopeWith(['docs-cores-v1'])
    const { result } = renderHook(() => useLiveDocCore(scope, '/w/notes.md'))
    await waitFor(() => expect(result.current).toEqual({ status: 'off' }))
    h.file = { core: 'markdown', on: true, liveView: true, opensMultiplayer: true }
    await act(async () => {
      for (const fn of events.handlers) fn({ kind: 'doc_cores_changed', core: 'markdown', on: true })
    })
    await waitFor(() => expect(result.current).toEqual({ status: 'live', core: 'markdown' }))
  })

  describe('while it is open live', () => {
    const says = async (over: Record<string, unknown>): Promise<void> => {
      h.file = { core: 'markdown', on: true, liveView: true, ...over }
      await act(async () => {
        for (const fn of events.handlers) fn({ kind: 'doc_cores_changed', core: 'markdown', on: true })
      })
      await act(() => new Promise<void>((r) => setTimeout(r, 0)))
    }
    const open = async (): Promise<{ result: { current: unknown }; rerender: (p: { path: string; epoch: number }) => void; unmount: () => void }> => {
      h.file = { core: 'markdown', on: true, liveView: true, opensMultiplayer: true }
      const view = renderHook((p: { path: string; epoch: number }) => useLiveDocCore(scope, p.path, p.epoch), { initialProps: { path: '/w/notes.md', epoch: 0 } })
      await waitFor(() => expect(view.result.current).toEqual(live))
      return view
    }
    const scope = scopeWith(['docs-cores-v1'])
    const live = { status: 'live', core: 'markdown' }

    it('guard: its kind goes off: whoever is in it stays, until it is opened again', async () => {
      const { result, unmount } = await open()
      await says({ opensMultiplayer: false })
      expect(result.current).toEqual(live)
      unmount()
      const again = renderHook(() => useLiveDocCore(scope, '/w/notes.md'))
      await waitFor(() => expect(again.result.current).toEqual({ status: 'off' }))
    })

    it('guard: a lost connection is no new opening', async () => {
      const { result, rerender } = await open()
      h.fail = true
      await says({ opensMultiplayer: false })
      expect(result.current).toEqual(live)
      h.fail = false
      rerender({ path: '/w/notes.md', epoch: 1 })
      await says({ opensMultiplayer: false })
      expect(result.current).toEqual(live)
    })

    it('guard: its session ended and the server doesn’t answer: the usual way', async () => {
      const { result, rerender } = await open()
      h.fail = true
      rerender({ path: '/w/notes.md', epoch: 1 })
      await waitFor(() => expect(result.current).toEqual({ status: 'off' }))
    })

    it('guard: its core goes off: out, as before; back on with the kind off it stays out', async () => {
      const { result } = await open()
      await says({ on: false, opensMultiplayer: false })
      expect(result.current).toEqual({ status: 'off' })
      await says({ opensMultiplayer: false })
      expect(result.current).toEqual({ status: 'off' })
    })

    it('guard: another file in the same view is an opening of its own', async () => {
      const { result, rerender } = await open()
      h.file = { core: 'markdown', on: true, liveView: true, opensMultiplayer: false }
      rerender({ path: '/w/other.md', epoch: 0 })
      await waitFor(() => expect(result.current).toEqual({ status: 'off' }))
    })
  })

  describe('while it is open live, where off is off for agents too (docs-core-types-gate-v1)', () => {
    const scope = scopeWith(['docs-cores-v1', 'docs-core-types-gate-v1'])
    const live = { status: 'live', core: 'markdown' }
    const says = async (over: Record<string, unknown>): Promise<void> => {
      h.file = { core: 'markdown', on: true, liveView: true, ...over }
      await act(async () => {
        for (const fn of events.handlers) fn({ kind: 'doc_cores_changed', core: 'markdown', on: true })
      })
      await act(() => new Promise<void>((r) => setTimeout(r, 0)))
    }
    const open = async (): Promise<{ result: { current: unknown }; rerender: (p: { path: string; epoch: number }) => void }> => {
      h.file = { core: 'markdown', on: true, liveView: true, opensMultiplayer: true }
      const view = renderHook((p: { path: string; epoch: number }) => useLiveDocCore(scope, p.path, p.epoch), { initialProps: { path: '/w/notes.md', epoch: 0 } })
      await waitFor(() => expect(view.result.current).toEqual(live))
      return view
    }

    it('guard: its kind goes off: out at once, as when its core goes off', async () => {
      const { result } = await open()
      await says({ opensMultiplayer: false })
      expect(result.current).toEqual({ status: 'off' })
    })

    it('guard: its session closed for its kind (4010): asked again, the usual way', async () => {
      const { result, rerender } = await open()
      h.file = { core: 'markdown', on: true, liveView: true, opensMultiplayer: false }
      rerender({ path: '/w/notes.md', epoch: 1 })
      await waitFor(() => expect(result.current).toEqual({ status: 'off' }))
    })

    it('guard: no answer is no reason to take it away; the next answer decides', async () => {
      const { result } = await open()
      h.fail = true
      await says({ opensMultiplayer: false })
      expect(result.current).toEqual(live)
      h.fail = false
      await says({ opensMultiplayer: false })
      expect(result.current).toEqual({ status: 'off' })
    })
  })

  it('guard: an older answer that comes after a newer one is dropped', async () => {
    const scope = scopeWith(['docs-cores-v1', 'docs-core-types-gate-v1'])
    held.on = true
    held.go = []
    try {
    h.file = { core: 'markdown', on: true, liveView: true, opensMultiplayer: true }
    const { result } = renderHook(() => useLiveDocCore(scope, '/w/notes.md'))
    // A second question, after the kind went off.
    h.file = { core: 'markdown', on: true, liveView: true, opensMultiplayer: false }
    await act(async () => {
      for (const fn of events.handlers) fn({ kind: 'doc_cores_changed', core: 'markdown', on: true })
    })
    // The newer answer first, then the older one.
    await act(async () => held.go[1]())
    expect(result.current).toEqual({ status: 'off' })
    await act(async () => held.go[0]())
    expect(result.current).toEqual({ status: 'off' })
    } finally {
      held.on = false
    }
  })

  it('guard: an opensMultiplayer that isn’t yes or no is an error, never a guess', () => {
    expect(() => parseLiveDocCore({ file: { core: 'markdown', on: true, liveView: true, opensMultiplayer: 'no' } })).toThrow(/opensMultiplayer/)
  })
})

describe('useLiveDocCore', () => {
  it('is live while the file’s core is on, and follows doc_cores_changed', async () => {
    h.file = { core: 'markdown', on: true, liveView: true }
    const scope = scopeWith(['docs-cores-v1'])
    const { result } = renderHook(() => useLiveDocCore(scope, '/w/notes.md'))
    await waitFor(() => expect(result.current).toEqual({ status: 'live', core: 'markdown' }))
    expect(h.gets[0]).toEqual({ route: 'docs/cores', params: { path: '/w/notes.md' } })
    h.file = { core: 'markdown', on: false, liveView: true }
    await act(async () => {
      for (const fn of events.handlers) fn({ kind: 'doc_cores_changed', core: 'markdown', on: false })
    })
    await waitFor(() => expect(result.current).toEqual({ status: 'off' }))
  })

  it('gives the any-file panel while its core is on, and follows the switch off', async () => {
    h.file = { core: 'any-file', on: true, liveView: false }
    const scope = scopeWith(['docs-cores-v1'])
    const { result } = renderHook(() => useLiveDocCore(scope, '/w/poster.psd'))
    await waitFor(() => expect(result.current).toEqual({ status: 'any-file' }))
    h.file = { core: 'any-file', on: false, liveView: false }
    await act(async () => {
      for (const fn of events.handlers) fn({ kind: 'doc_cores_changed', core: 'any-file', on: false })
    })
    await waitFor(() => expect(result.current).toEqual({ status: 'off' }))
  })

  it('gives a live deck its preview view while the Slides core is on, and today’s view when it is off', async () => {
    h.file = { core: 'slides', on: true, liveView: false }
    const scope = scopeWith(['docs-cores-v1'])
    const { result } = renderHook(() => useLiveDocCore(scope, '/w/talk.pptx'))
    await waitFor(() => expect(result.current).toEqual({ status: 'deck' }))
    h.file = { core: 'slides', on: false, liveView: false }
    await act(async () => {
      for (const fn of events.handlers) fn({ kind: 'doc_cores_changed', core: 'slides', on: false })
    })
    await waitFor(() => expect(result.current).toEqual({ status: 'off' }))
  })

  it('opens the real timeline on core timeline and on, whatever liveView says (it names a live text editor, not the socket)', () => {
    expect(stateFor({ core: 'timeline', on: true, liveView: false })).toEqual({ status: 'timeline' })
    expect(stateFor({ core: 'timeline', on: true, liveView: true })).toEqual({ status: 'timeline' })
    expect(stateFor({ core: 'timeline', on: false, liveView: false })).toEqual({ status: 'off' })
  })

  it('gives a timeline its live view only while the daemon serves it (the timeline core on), else today’s view', async () => {
    h.file = { core: 'timeline', on: true, liveView: false }
    const scope = scopeWith(['docs-cores-v1'])
    const { result } = renderHook(() => useLiveDocCore(scope, '/w/cut.otio'))
    await waitFor(() => expect(result.current).toEqual({ status: 'timeline' }))
    h.file = { core: 'timeline', on: false, liveView: false }
    await act(async () => {
      for (const fn of events.handlers) fn({ kind: 'doc_cores_changed', core: 'timeline', on: false })
    })
    await waitFor(() => expect(result.current).toEqual({ status: 'off' }))
  })

  it('keeps today’s view for a core with no live editor, an error, or an older server', async () => {
    // A scope is one object for a server's life (a new one every render
    // would be a new server every render).
    const current = scopeWith(['docs-cores-v1'])
    const older = scopeWith([])
    h.file = { core: 'board', on: true, liveView: false }
    const a = renderHook(() => useLiveDocCore(current, '/w/plan.k5board'))
    await waitFor(() => expect(h.gets.length).toBe(1))
    await waitFor(() => expect(a.result.current).toEqual({ status: 'off' }))

    h.fail = true
    const b = renderHook(() => useLiveDocCore(current, '/w/notes.md'))
    // By path, not a count: under a full parallel run the total came out 3.
    await waitFor(() => expect(h.gets.some((g) => (g.params as { path?: string }).path === '/w/notes.md')).toBe(true))
    await waitFor(() => expect(b.result.current).toEqual({ status: 'off' }))

    a.unmount()
    b.unmount()
    h.fail = false
    h.gets = []
    const c = renderHook(() => useLiveDocCore(older, '/w/notes.md'))
    expect(c.result.current).toEqual({ status: 'off' })
    expect(h.gets).toEqual([])
  })
})
