// The held-docs feed (stores/held-docs-feed.ts): one snapshot per workspace,
// refetched when the daemon says it changed and when the socket reconnects.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  presence: new Set<(e: { projectId?: string; workspace: string; revision: number }) => void>(),
  hello: new Set<() => void>(),
  resync: new Set<() => void>(),
  fetch: vi.fn(),
  host: null as null | (() => void),
}))
vi.mock('@/stores/connect-host', () => ({
  onActiveHostChange: (fn: () => void) => ((h.host = fn), () => {}),
}))
vi.mock('@/stores/session-events', () => ({
  onDocPresenceChanged: (_s: unknown, fn: (e: { projectId?: string; workspace: string; revision: number }) => void) => (h.presence.add(fn), () => void h.presence.delete(fn)),
  onAppHello: (_s: unknown, fn: () => void) => (h.hello.add(fn), () => void h.hello.delete(fn)),
  onAppResync: (_s: unknown, fn: () => void) => (h.resync.add(fn), () => void h.resync.delete(fn)),
}))
vi.mock('@/lib/held-docs/held-docs-source', () => ({ fetchHeldDocs: h.fetch }))

import { fakeScope } from '@/test-utils/fake-scope'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { HELD_DOCS_FIRST_READ_MS, HELD_DOCS_LINGER_MS, heldDocsKey, presenceEventIsFor, resetHeldDocsFeedForTests, setHeldDocsFirstReadMsForTests, subscribeHeldDocs, useHeldDocsFeed } from './held-docs-feed'

const scope = fakeScope('studio.example.k2.dev')
const KEY = heldDocsKey(scope, 'p-website')
const ROOT = '/home/alex/projects/website'
let revision = 1
const snap = () => ({ revision, docs: [{ path: 'README.md', hasTab: false, agents: [] }] })
const flush = async (): Promise<void> => {
  for (let i = 0; i < 5; i++) await Promise.resolve()
}
/** The daemon's frame: `projectId` (the id the route takes) and the folder. */
const emit = (projectId: string, rev: number, folder = `/home/alex/projects/${projectId.replace(/^p-/, '')}`): void => {
  for (const fn of h.presence) fn({ projectId, workspace: folder, revision: rev })
}

beforeEach(() => {
  setHeldDocsFirstReadMsForTests(0)
  revision = 1
  h.fetch.mockReset()
  h.fetch.mockImplementation(async () => snap())
})
afterEach(() => {
  resetHeldDocsFeedForTests()
  vi.useRealTimers()
})

describe('the held-docs feed', () => {
  it('guard: the daemon\'s event refetches the snapshot', async () => {
    const stop = subscribeHeldDocs(scope, 'p-website', ROOT)
    await flush()
    expect(h.fetch).toHaveBeenCalledTimes(1)
    expect(h.fetch).toHaveBeenCalledWith(scope, 'p-website')
    expect(useHeldDocsFeed.getState().entries[KEY]).toMatchObject({ status: 'ready', snap: { revision: 1 } })

    revision = 2
    emit('p-website', 2)
    await flush()
    expect(h.fetch).toHaveBeenCalledTimes(2)
    expect(useHeldDocsFeed.getState().entries[KEY].snap?.revision).toBe(2)

    // Another workspace: nothing.
    emit('p-docs', 9)
    await flush()
    expect(h.fetch).toHaveBeenCalledTimes(2)
    stop()
  })

  it('guard: an event with the revision the snapshot already has is skipped', async () => {
    revision = 4
    const stop = subscribeHeldDocs(scope, 'p-website', ROOT)
    await flush()
    expect(h.fetch).toHaveBeenCalledTimes(1)
    emit('p-website', 4)
    await flush()
    expect(h.fetch).toHaveBeenCalledTimes(1)
    revision = 5
    emit('p-website', 5)
    await flush()
    expect(h.fetch).toHaveBeenCalledTimes(2)
    emit('p-website', 5)
    await flush()
    expect(h.fetch).toHaveBeenCalledTimes(2)
    stop()
  })

  it('a frame without projectId is matched by its folder', async () => {
    const stop = subscribeHeldDocs(scope, 'p-website', ROOT)
    await flush()
    revision = 2
    for (const fn of h.presence) fn({ workspace: `${ROOT}/`, revision: 2 })
    await flush()
    expect(h.fetch).toHaveBeenCalledTimes(2)
    for (const fn of h.presence) fn({ workspace: '/home/alex/projects/docs', revision: 3 })
    await flush()
    expect(h.fetch).toHaveBeenCalledTimes(2)
    stop()
  })

  it('guard: a reconnect refetches, and so does a resync', async () => {
    const stop = subscribeHeldDocs(scope, 'p-website', ROOT)
    await flush()
    expect(h.fetch).toHaveBeenCalledTimes(1)
    for (const fn of h.hello) fn()
    await flush()
    expect(h.fetch).toHaveBeenCalledTimes(2)
    for (const fn of h.resync) fn()
    await flush()
    expect(h.fetch).toHaveBeenCalledTimes(3)
    stop()
  })

  it('one fetch and one set of listeners per workspace, however many read it', async () => {
    vi.useFakeTimers()
    const a = subscribeHeldDocs(scope, 'p-website', ROOT)
    const b = subscribeHeldDocs(scope, 'p-website', ROOT)
    await flush()
    expect(h.fetch).toHaveBeenCalledTimes(1)
    expect(h.presence.size).toBe(1)
    expect(h.hello.size).toBe(1)
    a()
    b()
    // A remount within the linger keeps the listeners and fetches nothing.
    const c = subscribeHeldDocs(scope, 'p-website', ROOT)
    await flush()
    expect(h.fetch).toHaveBeenCalledTimes(1)
    c()
    vi.advanceTimersByTime(HELD_DOCS_LINGER_MS + 1)
    expect(h.presence.size).toBe(0)
    expect(h.hello.size).toBe(0)
  })

  it('fetches never overlap: one asked for in flight runs after it', async () => {
    let release: () => void = () => {}
    h.fetch.mockImplementationOnce(() => new Promise((r) => (release = () => r(snap()))))
    const stop = subscribeHeldDocs(scope, 'p-website', ROOT)
    emit('p-website', 5)
    emit('p-website', 6)
    expect(h.fetch).toHaveBeenCalledTimes(1)
    release()
    await flush()
    expect(h.fetch).toHaveBeenCalledTimes(2)
    stop()
  })

  it('guard: the first read waits, so it never queues in front of a workspace switch', async () => {
    vi.useFakeTimers()
    setHeldDocsFirstReadMsForTests(HELD_DOCS_FIRST_READ_MS)
    const stop = subscribeHeldDocs(scope, 'p-website', ROOT)
    await vi.advanceTimersByTimeAsync(HELD_DOCS_FIRST_READ_MS - 1)
    expect(h.fetch).toHaveBeenCalledTimes(0)
    await vi.advanceTimersByTimeAsync(1)
    expect(h.fetch).toHaveBeenCalledTimes(1)
    stop()
  })

  it('an event before the first read reads at once, and only once', async () => {
    vi.useFakeTimers()
    setHeldDocsFirstReadMsForTests(HELD_DOCS_FIRST_READ_MS)
    const stop = subscribeHeldDocs(scope, 'p-website', ROOT)
    emit('p-website', 2)
    await vi.advanceTimersByTimeAsync(0)
    expect(h.fetch).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(HELD_DOCS_FIRST_READ_MS * 2)
    expect(h.fetch).toHaveBeenCalledTimes(1)
    stop()
  })

  it('guard: a host switch drops the primary answers, cancels their reads, and reads again from the new server', async () => {
    vi.useFakeTimers()
    setHeldDocsFirstReadMsForTests(HELD_DOCS_FIRST_READ_MS)
    const primary = { ...fakeScope('studio.example.k2.dev'), id: 'primary', isPrimary: true }
    // Shown now, answered.
    const stop = subscribeHeldDocs(primary, 'p-website', ROOT)
    await vi.advanceTimersByTimeAsync(HELD_DOCS_FIRST_READ_MS)
    expect(h.fetch).toHaveBeenCalledTimes(1)
    // Left a moment ago (still lingering), and one never read: its first read is pending.
    subscribeHeldDocs(primary, 'p-old', '/home/alex/projects/old')()
    const pending = subscribeHeldDocs(primary, 'p-new', '/home/alex/projects/new')
    pending()
    expect(useHeldDocsFeed.getState().entries['primary|p-website']?.status).toBe('ready')
    h.fetch.mockClear()
    h.host?.()
    // Nothing of the old server's is kept: the shown one waits for the new server's answer.
    expect(Object.keys(useHeldDocsFeed.getState().entries)).toEqual(['primary|p-website'])
    expect(useHeldDocsFeed.getState().entries['primary|p-website']).toEqual({ status: 'loading', snap: null })
    await vi.advanceTimersByTimeAsync(HELD_DOCS_LINGER_MS * 2)
    // Only the shown workspace is read, once; nothing goes out for the others.
    expect(h.fetch.mock.calls.map((c) => c[1])).toEqual(['p-website'])
    expect(useHeldDocsFeed.getState().entries['primary|p-website']?.status).toBe('ready')
    stop()
  })

  it('guard: a read cut off by a host switch is ignored; workspace_not_found is an error, not "unsupported"', async () => {
    const cut = Object.assign(new Error('host switched'), { name: 'HostSwitchedError' })
    h.fetch.mockRejectedValueOnce(cut)
    let stop = subscribeHeldDocs(scope, 'p-website', ROOT)
    await flush()
    expect(useHeldDocsFeed.getState().entries[KEY]?.status).toBe('loading')
    stop()
    resetHeldDocsFeedForTests()
    setHeldDocsFirstReadMsForTests(0)
    h.fetch.mockRejectedValueOnce(new DaemonHttpError("no workspace 'p-website' on this server", 404, 'workspace_not_found'))
    stop = subscribeHeldDocs(scope, 'p-website', ROOT)
    await flush()
    expect(useHeldDocsFeed.getState().entries[KEY]?.status).toBe('error')
    stop()
  })

  it('guard: nobody reading, nothing sent: the first read is cancelled when the last reader goes', async () => {
    vi.useFakeTimers()
    setHeldDocsFirstReadMsForTests(HELD_DOCS_FIRST_READ_MS)
    const stop = subscribeHeldDocs(scope, 'p-website', ROOT)
    await vi.advanceTimersByTimeAsync(HELD_DOCS_FIRST_READ_MS - 100)
    stop()
    await vi.advanceTimersByTimeAsync(HELD_DOCS_LINGER_MS * 2)
    expect(h.fetch).toHaveBeenCalledTimes(0)
  })

  it('guard: the entry goes with the listeners, so an old count never flashes on a return', async () => {
    vi.useFakeTimers()
    const stop = subscribeHeldDocs(scope, 'p-website', ROOT)
    await vi.advanceTimersByTimeAsync(0)
    expect(useHeldDocsFeed.getState().entries[KEY]?.status).toBe('ready')
    stop()
    await vi.advanceTimersByTimeAsync(HELD_DOCS_LINGER_MS + 1)
    expect(useHeldDocsFeed.getState().entries[KEY]).toBeUndefined()
  })

  it('guard: an event names the workspace by its folder whatever the separators (a Windows server)', () => {
    expect(presenceEventIsFor({ workspace: 'C:\\Users\\alex\\ws\\' }, 'p-ws', 'C:/Users/alex/ws')).toBe(true)
    expect(presenceEventIsFor({ workspace: 'c:\\users\\alex\\ws' }, 'p-ws', 'C:\\Users\\alex\\ws')).toBe(true)
    expect(presenceEventIsFor({ workspace: 'C:\\Users\\alex\\other' }, 'p-ws', 'C:\\Users\\alex\\ws')).toBe(false)
  })

  it('a server without the route is unsupported (the button hides)', async () => {
    h.fetch.mockRejectedValueOnce(new DaemonHttpError('not found', 404, null))
    const stop = subscribeHeldDocs(scope, 'p-website', ROOT)
    await flush()
    expect(useHeldDocsFeed.getState().entries[KEY].status).toBe('unsupported')
    stop()
  })
})
