// @vitest-environment jsdom
// A tab closes while a save is under way. That save clears the draft only if it
// saved all that was typed.
import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { cleanup, renderHook } from '@testing-library/react'

const net = vi.hoisted(() => ({ gate: Promise.resolve() as Promise<unknown>, sent: [] as string[], fail: null as Error | null }))
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: async () => ({}),
  daemonCliPost: async (_scope: unknown, _route: string, body: { content: string }) => {
    net.sent.push(body.content)
    await net.gate
    if (net.fail) throw net.fail
    return { ok: true }
  },
}))

import { primaryScope } from '@/kessel/server-scope'
import { HostSwitchedError } from '@/lib/daemon-cli'
import { getDraft, OWN_DRAFTS, putDraft, resetDraftsForTests } from './drafts'
import { useSaveModel, type SaveModelOptions } from './useSaveModel'

const FILE = '/ws/a.md'
const settle = (ms = 30): Promise<void> => new Promise((r) => setTimeout(r, ms))
beforeEach(() => {
  globalThis.indexedDB = new IDBFactory()
  resetDraftsForTests()
  net.sent = []
  net.fail = null
})
afterEach(cleanup)

it.each([
  ['typed on meanwhile: that text stays', 'first and more', 'first and more'],
  ['guard: nothing typed since: none is left', 'first', null],
])('%s', async (_what, last, left) => {
  let go = (_: unknown): void => {}
  net.gate = new Promise((r) => (go = r))
  const o = (text: string): SaveModelOptions => ({ scope: primaryScope(), filePath: FILE, base: 'disk', baseAbsent: false, text, locked: false, setText: () => {}, setBase: () => {} })
  const view = renderHook((p: SaveModelOptions) => useSaveModel(p), { initialProps: o('disk') })
  await settle()
  view.rerender(o('first'))
  view.result.current.saveNow()
  await settle()
  expect(net.sent).toEqual(['first'])
  view.rerender(o(last))
  view.unmount()
  // As the closing tab does it.
  await putDraft(OWN_DRAFTS, FILE, last, 'disk')
  go(null)
  await settle()
  expect((await getDraft(OWN_DRAFTS, FILE))?.text ?? null).toBe(left)
})

it('the window goes to another server while it saves: it says not saved, and the next letter tries again', async () => {
  net.gate = Promise.resolve()
  net.fail = new HostSwitchedError('a', 'b')
  const o = (text: string): SaveModelOptions => ({ scope: primaryScope(), filePath: FILE, base: 'disk', baseAbsent: false, text, locked: false, setText: () => {}, setBase: () => {} })
  const view = renderHook((p: SaveModelOptions) => useSaveModel(p), { initialProps: o('first') })
  await settle()
  view.result.current.saveNow()
  await settle()
  expect([view.result.current.state.phase, view.result.current.notice]).toEqual(['failed', null])
  net.fail = null
  view.rerender(o('first and more'))
  await vi.waitFor(() => expect(net.sent.at(-1)).toBe('first and more'), { timeout: 3000 })
})
