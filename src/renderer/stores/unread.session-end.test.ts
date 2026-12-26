// A login's session ends on the window's server (an expiry, another
// person's sign-in) while one of its unread requests is still on its way:
// the answer, its error and its follow-up are that login's and do nothing
// for the next one. (Another server's: unread.other-server.test.ts.)
//
// The daemon-cli layer, the session-events bus and the host store are
// mocked at the module boundary (as in unread.test.ts); every request is
// held until the test answers it.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const ev = vi.hoisted(() => ({
  read: [] as Array<(e: Record<string, unknown>) => void>,
  hello: [] as Array<() => void>,
}))
vi.mock('@/stores/session-events', async () => {
  const { expectPrimaryScope } = await import('@/test-utils/scope')
  return {
    onReadStateChanged: vi.fn((scope: unknown, fn: (e: Record<string, unknown>) => void) => {
      expectPrimaryScope(scope)
      ev.read.push(fn)
      return () => undefined
    }),
    onAppHello: vi.fn((scope: unknown, fn: () => void) => {
      expectPrimaryScope(scope)
      ev.hello.push(fn)
      return () => undefined
    }),
  }
})

const reconnect = vi.hoisted(() => ({ connected: [] as Array<() => void> }))
vi.mock('@/lib/daemon-reconnect', () => ({
  onDaemonConnected: vi.fn((fn: () => void) => void reconnect.connected.push(fn)),
}))

const host = vi.hoisted(() => ({
  key: 'local',
  changes: [] as Array<() => void>,
}))
vi.mock('@/stores/connect-host', () => ({
  activeHostKey: () => host.key,
  onActiveHostChange: vi.fn((fn: () => void) => {
    host.changes.push(fn)
    return () => undefined
  }),
  useConnectHostStore: { getState: () => ({ activeHost: 'local' }) },
}))

const cli = vi.hoisted(() => ({
  get: vi.fn(async (_path: string, _q?: unknown): Promise<unknown> => ({})),
  post: vi.fn(async (_path: string, _body?: unknown): Promise<unknown> => ({})),
}))
vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    daemonCliGet: primaryOnly((path: string, q?: unknown) => cli.get(path, q)),
    daemonCliPost: primaryOnly((path: string, body?: unknown) => cli.post(path, body)),
  }
})

import {
  __resetUnreadForTests,
  clearWindowSessionFacts,
  initUnreadEvents,
  useUnreadStore,
} from '@/stores/unread'
import { noteServerVersion } from '@/kessel/server-scope'

function entry(over: Record<string, unknown>): Record<string, unknown> {
  return { kind: 'thread', id: 'c1', projectId: 'p1', seq: 3, lastReadSeq: 3, lastSeq: 5, unread: 2, waiting: 1, muted: false, ...over }
}
const summary = (rows: Record<string, unknown>[], total: number, waitingTotal: number) => ({ ok: true, person: 'x', total, waitingTotal, byConversation: rows, muted: [] })
const ALICE = summary([entry({}), entry({ id: 'c2', unread: 0, waiting: 2 })], 2, 3)
const BOB = summary([], 0, 0)

/** Requests held until answered, in order. */
let held: Array<{ path: string; body: unknown; answer: (v: unknown) => void; fail: (e: unknown) => void }> = []
const hold = (path: string, body?: unknown) =>
  new Promise<unknown>((answer, fail) => held.push({ path, body, answer, fail }))

async function flush(): Promise<void> {
  for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 0))
}
const seen = () => {
  const s = useUnreadStore.getState()
  return { keys: Object.keys(s.byKey), total: s.total, waitingTotal: s.waitingTotal }
}

beforeEach(async () => {
  __resetUnreadForTests()
  noteServerVersion('local', '0.47.7', ['thread-read-v1'])
  host.key = 'local'
  host.changes = []
  ev.read = []
  ev.hello = []
  reconnect.connected = []
  held = []
  cli.get.mockReset()
  cli.post.mockReset()
  cli.get.mockImplementation(async () => ALICE)
  initUnreadEvents()
  await flush()
  cli.get.mockImplementation((path: string) => hold(path))
  cli.post.mockImplementation((path: string, body?: unknown) => hold(path, body))
  cli.get.mockClear()
})

afterEach(() => {
  noteServerVersion('local', '0.47.7', ['thread-read-v1'])
})

describe('the window’s server: a request of the old login answers after its session ended', () => {
  it('guard: her summary held back, her session ends, Bob signs in, her answer arrives: nothing of hers', async () => {
    expect(seen().waitingTotal).toBe(3)
    void useUnreadStore.getState().refresh()
    const hers = held.shift()!
    clearWindowSessionFacts()
    void useUnreadStore.getState().refresh()
    held.shift()!.answer(BOB)
    await flush()
    hers.answer(ALICE)
    await flush()
    expect(seen()).toEqual({ keys: [], total: 0, waitingTotal: 0 })
  })

  it('guard: one read with a later one waiting behind it: her answer writes nothing, and her later seq is never sent under the next login', async () => {
    void useUnreadStore.getState().markRead('thread', 'c1', 4)
    void useUnreadStore.getState().markRead('thread', 'c1', 5)
    expect(held.map((h) => h.path)).toEqual(['thread/read'])
    const hers = held.shift()!
    clearWindowSessionFacts()
    hers.answer({ ok: true, changed: true, ...entry({ lastReadSeq: 4, unread: 1, waiting: 1 }), total: 1, waitingTotal: 3 })
    await flush()
    expect(seen()).toEqual({ keys: [], total: 0, waitingTotal: 0 })
    expect(held).toEqual([])
    expect(cli.post).toHaveBeenCalledTimes(1)
  })

  it('guard: her read fails after her session ended: no reread for her', async () => {
    void useUnreadStore.getState().markRead('thread', 'c1', 4)
    const hers = held.shift()!
    clearWindowSessionFacts()
    hers.fail(new Error('expired'))
    await flush()
    expect(cli.get).not.toHaveBeenCalled()
  })

  it('guard: her mute answers after her session ended: nothing of hers', async () => {
    const muting = useUnreadStore.getState().setMuted('thread', 'c1', true)
    const hers = held.shift()!
    clearWindowSessionFacts()
    hers.answer({ ok: true, changed: true, ...entry({ muted: true }), total: 0, waitingTotal: 3 })
    await muting
    expect(seen()).toEqual({ keys: [], total: 0, waitingTotal: 0 })
  })
})
