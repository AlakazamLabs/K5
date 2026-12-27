// @vitest-environment jsdom
// A drawing's place on screen goes to who's here only while drawings open in
// multiplayer on this server: the same answer that opens a file live.

import React from 'react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { act, cleanup, render } from '@testing-library/react'

const h = vi.hoisted(() => ({ fail: false, file: null as unknown, posts: [] as string[], changed: new Set<() => void>(), hold: false, go: [] as Array<() => void> }))
vi.mock('@/lib/daemon-cli', async (orig) => ({ ...(await orig<typeof import('@/lib/daemon-cli')>()), daemonCliGet: async () => {
    if (h.hold) {
      const file = h.file
      return new Promise((r) => h.go.push(() => r({ ok: true, cores: [], file })))
    }
    if (h.fail) throw new Error('offline')
    return { ok: true, cores: [], file: h.file }
  } }))
vi.mock('@/lib/docs-tier0', () => ({ postTier0View: async (_s: unknown, path: string) => void h.posts.push(path) }))
vi.mock('@/stores/session-events', async (orig) => ({
  ...(await orig<typeof import('@/stores/session-events')>()),
  onDocCoresChanged: (_s: unknown, fn: () => void) => {
    h.changed.add(fn)
    return () => void h.changed.delete(fn)
  },
}))
vi.mock('@/components/Room/RoomContext', () => ({ useOptionalRoom: () => room }))
vi.mock('@/contexts/TabVisibilityContext', () => ({ useIsTabVisible: () => true }))

import { useViewportPresence } from './useViewportPresence'

const room = { scope: { connectionKey: 'k', serverSupports: (_f: string): boolean => true } }
let show: (x: number) => void = () => {}
const Drawing = (): null => {
  const tell = useViewportPresence('/w/plan.dxf')
  show = (x) => tell({ x, y: 0, w: 100, h: 100 }, null)
  return null
}
const settle = (ms = 30): Promise<void> => act(() => new Promise<void>((r) => setTimeout(r, ms)))

beforeEach(() => {
  h.posts = []
  h.fail = false
  room.scope.connectionKey = 'k'
  room.scope.serverSupports = () => true
  h.hold = false
  h.go = []
  h.changed.clear()
})
afterEach(cleanup)

for (const [name, over, posts] of [
  ['their kind is off, the core on: nothing goes out', { opensMultiplayer: false }, false],
  ['their kind is on: it does', { opensMultiplayer: true }, true],
  ['a server that doesn’t say: by the core, as before', {}, true],
] as const)
  it(`guard: drawings: ${name}`, async () => {
    h.file = { core: 'cad', on: true, liveView: false, ...over }
    render(<Drawing />)
    await settle()
    act(() => show(10))
    await settle(400)
    expect(h.posts.length > 0).toBe(posts)
  })

for (const gate of [true, false])
  it(`guard: drawings: their kind goes off while one is open: ${gate ? 'nothing more goes out, as when the core goes off' : 'before the gate, this view goes on until the core does'}`, async () => {
    if (!gate) room.scope.serverSupports = (f: string) => f !== 'docs-core-types-gate-v1'
    h.file = { core: 'cad', on: true, liveView: false, opensMultiplayer: true }
    render(<Drawing />)
    await settle()
    const change = async (over: Record<string, unknown>): Promise<number> => {
      h.file = { core: 'cad', on: true, liveView: false, opensMultiplayer: false, ...over }
      act(() => h.changed.forEach((fn) => fn()))
      await settle()
      h.posts = []
      act(() => show(Math.random() * 1000))
      await settle(400)
      return h.posts.length
    }
    expect((await change({})) > 0).toBe(!gate)
    expect(await change({ on: false })).toBe(0)
  })

for (const answers of [true, false])
  it(`guard: drawings: the window went to another server where their kind is off (${answers ? 'it answers' : 'no answer yet'}): nothing goes out there`, async () => {
    h.file = { core: 'cad', on: true, liveView: false, opensMultiplayer: true }
    render(<Drawing />)
    await settle()
    // The same scope object, another server.
    room.scope.connectionKey = 'other'
    h.file = { core: 'cad', on: true, liveView: false, opensMultiplayer: false }
    h.fail = !answers
    act(() => h.changed.forEach((fn) => fn()))
    await settle()
    h.posts = []
    act(() => show(500))
    await settle(400)
    expect(h.posts).toEqual([])
  })

it('guard: drawings: an older answer that comes after a newer one is dropped', async () => {
  h.hold = true
  h.file = { core: 'cad', on: true, liveView: false, opensMultiplayer: false }
  render(<Drawing />)
  // The kind turned on meanwhile: the newer answer says on.
  h.file = { core: 'cad', on: true, liveView: false, opensMultiplayer: true }
  act(() => h.changed.forEach((fn) => fn()))
  await act(async () => h.go[1]())
  await act(async () => h.go[0]())
  await settle()
  act(() => show(10))
  await settle(400)
  expect(h.posts.length).toBeGreaterThan(0)
})
