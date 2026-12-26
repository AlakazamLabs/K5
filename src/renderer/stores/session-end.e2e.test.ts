// @vitest-environment jsdom
//
// A server's session ends, through the app's real stores (the pool, the
// saved logins, Home's rooms, activity, unread, Grok Bots), no stand-ins
// for them: Alice's token expires on another server and her saved password
// no longer works, then Bob signs in there by hand. Nothing of hers is left
// in Home's needs-you (line, rings, group marks), its rooms (closed without
// a save through his login), that server's activity, or its Grok Bots. A
// silent sign-in of Alice's own keeps everything. The window's own server:
// its activity and unread go with an ended session, and are read again for
// the login that stands next, with or without a socket saying hello.

import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'

// The keychain holds Alice's saved password (the one she signed in with).
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => (cmd === 'k2_secret_get' ? 'alice-pw' : null)),
}))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
/** What the window's own server answers, by route (else nothing). */
const own = vi.hoisted(() => ({ answers: {} as Record<string, unknown> }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => own.answers[route] ?? {}),
  daemonCliPost: vi.fn(async () => ({})),
  withHostCliSlot: async <T,>(_scope: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))

import { hostPool } from '@/lib/host-pool-instance'
import { daemonCliGet } from '@/lib/daemon-cli'
import { asSilentLogin } from '@/lib/connect-host-hooks'
import { loginCoordinator } from '@/lib/host-login-coord'
import { __resetAutoSignInForTests } from '@/lib/auto-sign-in'
import { homeRooms } from './home-rooms'
import { useConnectHostStore, type ConnectHost } from './connect-host'
import { useHomesStore } from './homes'
import { useUnreadStore } from './unread'
import { useGrokBotsStore } from './grokbots'
import { activityStore, attachActivity, __seedActivityForTests } from './activity'
import { bootSessionEnd } from './session-end'
import { homeNeedsYou, readHomeNeedsYouInputs } from '@/components/Home/home-needs-you'
import { noteServerVersion, primaryScope } from '@/kessel/server-scope'

bootSessionEnd()

const KEY = 'b.example.k2.dev'
const ROW = `bee::${KEY}`
const host = (token: string, username: string): ConnectHost =>
  ({ id: 'b', label: 'Box B', hostname: KEY, port: 443, secure: true, username, token, remember: true, lastConnectedAt: null }) as ConnectHost
const waiting = { workspaceId: 'rb', status: 'permission', display: 'waiting', live: true, busy: false, counts: { working: 0, monitoring: 0, waiting: 1, unverifiable: 0, idle: 0 } }

/** Box B: who its live sessions are, and Alice's password there now. */
const sessionsOnB = new Map<string, string>()
let alicePassword = 'alice-pw'
let minted = 0
const fetchMock = vi.fn(async (input: string, init?: RequestInit) => {
  const u = new URL(input)
  const token = u.searchParams.get('token') ?? ''
  if (u.pathname === '/cli/auth/login') {
    const body = JSON.parse(String(init?.body ?? '{}')) as { username?: string; password?: string }
    if (body.username !== 'alice' || body.password !== alicePassword) return new Response(JSON.stringify({ error: 'invalid username or password' }), { status: 401 })
    const fresh = `tok-alice-${++minted}`
    sessionsOnB.set(fresh, 'alice')
    return new Response(JSON.stringify({ token: fresh, mustChangePassword: false }), { status: 200 })
  }
  if (u.pathname === '/cli/settings/get') return new Response('{}', { status: 200 })
  if (u.pathname === '/boot-status') return new Response(JSON.stringify({ version: '0.47.7', protocol: 1, phase: 'ready', instanceId: 'b', features: ['activity-live-busy'] }), { status: 200 })
  if (u.pathname === '/cli/auth/whoami') {
    const who = sessionsOnB.get(token)
    if (!who) return new Response(JSON.stringify({ error: 'expired' }), { status: 401 })
    return new Response(JSON.stringify({ username: who, owner: false, role: 'member', mustChangePassword: false }), { status: 200 })
  }
  if (u.pathname === '/cli/presence/summary') {
    const who = sessionsOnB.get(token)
    if (!who) return new Response('{}', { status: 401 })
    const mine = who === 'alice' ? [waiting] : []
    return new Response(JSON.stringify({ workspaces: [{ workspaceId: 'rb', handle: 'bee', name: 'Bee', path: '/w/bee', count: 0, people: [] }], agentActivity: mine }), { status: 200 })
  }
  throw new Error(`unexpected fetch ${input}`)
})
vi.stubGlobal('fetch', fetchMock)
afterAll(() => vi.unstubAllGlobals())

/** Home's line, group marks and kept rings, as the app reads them. */
function homeSays(): { names: string[]; groups: string[] } {
  return homeNeedsYou(readHomeNeedsYouInputs(primaryScope()))
}

/** Alice's room on Box B, open (not on screen). */
function aliceRoom(): void {
  const room = { key: `room-${Math.random()}`, dispose: vi.fn(async () => {}), activityView: activityStore({ id: `host:${KEY}` }), cwd: () => '/w/bee' }
  homeRooms.store.setState((s) => ({
    entries: { ...s.entries, [ROW]: { address: ROW, hostKey: KEY, label: 'Bee', phase: 'open', error: null, room, access: 'use', generation: 1 } as never },
  }))
}

beforeEach(async () => {
  await homeRooms.closeAll()
  sessionsOnB.clear()
  sessionsOnB.set('tok-alice', 'alice')
  alicePassword = 'alice-pw'
  loginCoordinator.clearBlock(KEY)
  // The automatic sign-in budget is per window and kept on disk: each test
  // its own.
  localStorage.clear()
  __resetAutoSignInForTests()
  useConnectHostStore.setState({ activeHost: 'local', connectionStatus: 'connected', hosts: [host('tok-alice', 'alice')] } as never)
  hostPool.syncLogins()
  useHomesStore.setState({
    homes: [
      { id: 'g1', name: 'Studio', rows: [] },
      { id: 'g2', name: 'Bakery', rows: [{ address: ROW, workspaceId: 'rb', label: 'Bee' }] },
    ],
    selectedId: 'g1',
  } as never)
  await hostPool.check(KEY)
  __seedActivityForTests({ id: `host:${KEY}` } as never, {
    workspaces: [{ projectId: 'rb', workspacePath: '/w/bee', display: 'waiting', counts: { working: 0, monitoring: 0, waiting: 1, unverifiable: 0, idle: 0 }, since: null }],
  })
  useGrokBotsStore.setState({ byHost: { [KEY]: { list: { enabled: true, sendEnabled: true, installed: true, status: { reachable: true, busy: false, activeAgentId: null }, agents: [] }, error: null, loading: false, at: Date.now() } }, open: { hostKey: KEY, agentId: 'helper' } } as never)
})

describe('a server’s session ends, through the real stores', () => {
  it('guard: Alice’s token expires and her saved password no longer works, then Bob signs in by hand: nothing of hers is left', async () => {
    expect(homeSays()).toEqual({ names: ['Bee (in Bakery)'], groups: ['g2'] })
    aliceRoom()
    const room = homeRooms.store.getState().entries[ROW]!.room as unknown as { dispose: ReturnType<typeof vi.fn> }

    // Her token expires and her password was changed elsewhere: the saved
    // one is refused.
    sessionsOnB.clear()
    alicePassword = 'changed'
    await hostPool.check(KEY)
    expect(useConnectHostStore.getState().hosts[0]!.token).toBe('')

    // Bob signs in by hand.
    sessionsOnB.set('tok-bob', 'bob')
    useConnectHostStore.setState({ hosts: [host('', 'bob')] } as never)
    useConnectHostStore.getState().setHostToken('b', 'tok-bob', { signIn: true })
    await hostPool.check(KEY)

    expect(homeSays()).toEqual({ names: [], groups: [] })
    expect(hostPool.entry(KEY)?.activity).toEqual([])
    expect(homeRooms.store.getState().entries[ROW]).toBeUndefined()
    // Her room closed without saving through his login.
    expect(room.dispose).toHaveBeenCalledWith({ save: false })
    expect(activityStore({ id: `host:${KEY}` }).getState().workspaces.size).toBe(0)
    expect(useGrokBotsStore.getState().byHost[KEY]?.list ?? null).toBeNull()
    expect(useGrokBotsStore.getState().open).toBeNull()
  })

  it('guard: her token expires and her saved password signs her in again: all of it is kept', async () => {
    aliceRoom()
    const room = homeRooms.store.getState().entries[ROW]!.room as unknown as { dispose: ReturnType<typeof vi.fn> }
    sessionsOnB.clear()
    await hostPool.check(KEY)
    expect(useConnectHostStore.getState().hosts[0]!.token).toMatch(/^tok-alice-\d+$/)
    expect(homeRooms.store.getState().entries[ROW]?.phase).toBe('open')
    expect(room.dispose).not.toHaveBeenCalled()
    expect(activityStore({ id: `host:${KEY}` }).getState().workspaces.size).toBe(1)
    expect(useGrokBotsStore.getState().open?.hostKey).toBe(KEY)
    // Her room closed by hand: the row reads its server's kept summary.
    await homeRooms.close(ROW)
    expect(homeSays()).toEqual({ names: ['Bee (in Bakery)'], groups: ['g2'] })
  })
})

describe('another server: the pool says the login ended, then a new login stands: read once for it', () => {
  // The saved logins are in memory (the keychain answered), so a check of a
  // remembered server with no token reads it at once.
  beforeAll(async () => {
    await useConnectHostStore.getState().hydrateFromDisk().catch(() => {})
  })
  const tick = async () => {
    await new Promise((r) => setTimeout(r, 0))
    for (let i = 0; i < 8; i++) await Promise.resolve()
  }
  const summariesFor = (token: string) =>
    fetchMock.mock.calls.filter(([url]) => {
      const u = new URL(String(url))
      return u.pathname === '/cli/presence/summary' && u.searchParams.get('token') === token
    }).length

  it('guard: 401, the saved password refused (the pool says signin-required, the token gone), Bob by hand: read once for him', async () => {
    sessionsOnB.clear()
    alicePassword = 'changed'
    await hostPool.check(KEY)
    expect(useConnectHostStore.getState().hosts[0]!.token).toBe('')
    // The next check (the poll) says so for the login held now: none.
    await hostPool.check(KEY)
    expect(hostPool.entry(KEY)?.auth).toBe('signin-required')
    fetchMock.mockClear()
    sessionsOnB.set('tok-bob', 'bob')
    useConnectHostStore.setState({ hosts: [host('', 'bob')] } as never)
    useConnectHostStore.getState().setHostToken('b', 'tok-bob', { signIn: true })
    await tick()
    expect(summariesFor('tok-bob')).toBe(1)
  })

  it('the pool says rotate-required (a temporary password), then the new full token: read once for it', async () => {
    hostPool.store.setState((st) => ({ entries: { ...st.entries, [KEY]: { ...st.entries[KEY]!, auth: 'ok' } } }))
    useConnectHostStore.getState().setHostToken('b', 'tok-temp', { restricted: true })
    // The pool's word about that login (as its sign-in writes it).
    sessionsOnB.set('tok-temp', 'alice')
    await hostPool.check(KEY)
    hostPool.store.setState((st) => ({ entries: { ...st.entries, [KEY]: { ...st.entries[KEY]!, auth: 'rotate-required' } } }))
    expect(hostPool.entry(KEY)?.auth).toBe('rotate-required')
    fetchMock.mockClear()
    sessionsOnB.set('tok-full', 'alice')
    useConnectHostStore.getState().setHostToken('b', 'tok-full', { signIn: true })
    await tick()
    expect(summariesFor('tok-full')).toBe(1)
  })

  it('guard: a server with no token from the start (the pool says signin-required), then a sign-in: read once for it', async () => {
    // Its saved password is no longer right: no sign-in by itself.
    alicePassword = 'changed'
    useConnectHostStore.setState({ hosts: [host('', 'alice')] } as never)
    hostPool.syncLogins()
    await hostPool.check(KEY)
    await hostPool.check(KEY)
    expect(hostPool.entry(KEY)?.auth).toBe('signin-required')
    fetchMock.mockClear()
    sessionsOnB.set('tok-new', 'alice')
    useConnectHostStore.getState().setHostToken('b', 'tok-new', { signIn: true })
    await tick()
    expect(summariesFor('tok-new')).toBe(1)
  })
})

describe('the window’s own server’s session ends, through the real stores', () => {
  const seedOwn = (): void => {
    __seedActivityForTests(primaryScope(), {
      workspaces: [{ projectId: 'pd', workspacePath: '/w/docs', display: 'waiting', counts: { working: 0, monitoring: 0, waiting: 1, unverifiable: 0, idle: 0 }, since: null }],
    })
    useUnreadStore.setState({
      byKey: { 'thread:c1': { kind: 'thread', id: 'c1', projectId: 'pd', lastReadSeq: 0, lastSeq: 1, unread: 1, waiting: 1, muted: false, mutedUntil: null } },
      total: 2,
      waitingTotal: 1,
    } as never)
  }
  const heard = () => ({ activity: activityStore(primaryScope()).getState().workspaces.size, unread: Object.keys(useUnreadStore.getState().byKey).length })

  it('guard: it expires, then Bob signs in by hand in the same window: nothing of Alice’s in its activity or unread', () => {
    const alice = host('tok-alice', 'alice')
    useConnectHostStore.setState({ activeHost: alice, hosts: [alice] } as never)
    hostPool.syncLogins()
    seedOwn()
    expect(heard()).toEqual({ activity: 1, unread: 1 })
    const gone = host('', 'alice')
    useConnectHostStore.setState({ hosts: [gone], activeHost: gone, connectionStatus: 'connecting' } as never)
    expect(heard()).toEqual({ activity: 0, unread: 0 })
    seedOwn()
    const bob = host('', 'bob')
    useConnectHostStore.setState({ hosts: [bob], activeHost: bob } as never)
    useConnectHostStore.getState().setHostToken('b', 'tok-bob', { signIn: true })
    expect(heard()).toEqual({ activity: 0, unread: 0 })
  })

  it('guard: a silent sign-in of Alice’s own clears nothing there', async () => {
    const alice = host('tok-alice', 'alice')
    useConnectHostStore.setState({ activeHost: alice, hosts: [alice] } as never)
    hostPool.syncLogins()
    seedOwn()
    await asSilentLogin(KEY, async () => useConnectHostStore.getState().setHostToken('b', 'tok-alice-2', { silent: true }))
    expect(heard()).toEqual({ activity: 1, unread: 1 })
  })
})

describe('a login stands again after the session ended: read again for it', () => {
  const tick = async () => {
    await new Promise((r) => setTimeout(r, 0))
    for (let i = 0; i < 5; i++) await Promise.resolve()
  }
  const waitsIn = (projectId: string) => ({
    instanceId: 'inst-b',
    seq: 1,
    serverNow: Date.now(),
    staleAfterSecs: 1800,
    rows: [],
    workspaces: [{ projectId, workspacePath: `/w/${projectId}`, display: 'waiting', counts: { working: 0, monitoring: 0, waiting: 1, unverifiable: 0, idle: 0 }, since: null }],
  })
  const thread = (id: string) => ({ kind: 'thread', id, projectId: 'pd', seq: 1, lastReadSeq: 0, lastSeq: 1, unread: 1, waiting: 1, muted: false })

  it('guard: the window’s own server, no reconnect: Bob’s activity and unread are read for him, once', async () => {
    const alice = host('tok-alice', 'alice')
    useConnectHostStore.setState({ activeHost: alice, hosts: [alice], connectionStatus: 'connected' } as never)
    hostPool.syncLogins()
    noteServerVersion(primaryScope().hostKey, '0.47.7', ['thread-read-v1', 'daemon-activity'])
    own.answers = { 'activity/snapshot': waitsIn('pa'), 'thread/unread': { ok: true, total: 1, waitingTotal: 1, byConversation: [thread('c-alice')] } }
    const detach = attachActivity(primaryScope())
    await tick()
    await useUnreadStore.getState().refresh()
    expect([...activityStore(primaryScope()).getState().workspaces.values()].map((w) => w.projectId)).toEqual(['pa'])
    // Her session ends; what the server says now is for Bob.
    const gone = host('', 'alice')
    useConnectHostStore.setState({ hosts: [gone], activeHost: gone, connectionStatus: 'connecting' } as never)
    expect(activityStore(primaryScope()).getState().workspaces.size).toBe(0)
    own.answers = { 'activity/snapshot': waitsIn('pd'), 'thread/unread': { ok: true, total: 1, waitingTotal: 1, byConversation: [thread('c-bob')] } }
    const bob = host('', 'bob')
    useConnectHostStore.setState({ hosts: [bob], activeHost: bob } as never)
    useConnectHostStore.getState().setHostToken('b', 'tok-bob', { signIn: true })
    await tick()
    expect([...activityStore(primaryScope()).getState().workspaces.values()].map((w) => w.projectId)).toEqual(['pd'])
    expect(Object.keys(useUnreadStore.getState().byKey)).toEqual(['thread:c-bob'])
    detach()
  })

  /** Alice signed in on the window's own server, its feed attached. */
  async function aliceOnTheWindowServer(): Promise<() => void> {
    const alice = host('tok-alice', 'alice')
    useConnectHostStore.setState({ activeHost: alice, hosts: [alice], connectionStatus: 'connected' } as never)
    hostPool.syncLogins()
    noteServerVersion(primaryScope().hostKey, '0.47.7', ['thread-read-v1', 'daemon-activity'])
    own.answers = { 'activity/snapshot': waitsIn('pa'), 'thread/unread': { ok: true, total: 1, waitingTotal: 1, byConversation: [thread('c-alice')] } }
    const detach = attachActivity(primaryScope())
    await tick()
    return detach
  }
  const ownReads = () => vi.mocked(daemonCliGet).mock.calls.filter(([, route]) => route === 'activity/snapshot' || route === 'thread/unread').length

  it('guard: Bob signs in and his token is renewed silently in the same moment: he still gets his own read-again', async () => {
    const detach = await aliceOnTheWindowServer()
    own.answers = { 'activity/snapshot': waitsIn('pd'), 'thread/unread': { ok: true, total: 1, waitingTotal: 1, byConversation: [thread('c-bob')] } }
    const bob = host('', 'bob')
    useConnectHostStore.setState({ hosts: [bob], activeHost: bob } as never)
    useConnectHostStore.getState().setHostToken('b', 'tok-bob', { signIn: true })
    await asSilentLogin(KEY, async () => useConnectHostStore.getState().setHostToken('b', 'tok-bob-2', { silent: true }))
    await tick()
    expect([...activityStore(primaryScope()).getState().workspaces.values()].map((w) => w.projectId)).toEqual(['pd'])
    expect(Object.keys(useUnreadStore.getState().byKey)).toEqual(['thread:c-bob'])
    detach()
  })

  it('guard: signed out in another window (its token still here): nothing of hers is read again; signing in again reads for the new login', async () => {
    const detach = await aliceOnTheWindowServer()
    vi.mocked(daemonCliGet).mockClear()
    hostPool.noteSignedOut(KEY)
    await tick()
    expect(useConnectHostStore.getState().hosts[0]!.token).toBe('tok-alice')
    expect(ownReads()).toBe(0)
    expect(activityStore(primaryScope()).getState().workspaces.size).toBe(0)
    own.answers = { 'activity/snapshot': waitsIn('pd'), 'thread/unread': { ok: true, total: 1, waitingTotal: 1, byConversation: [thread('c-again')] } }
    useConnectHostStore.getState().setHostToken('b', 'tok-alice-again', { signIn: true })
    await tick()
    expect([...activityStore(primaryScope()).getState().workspaces.values()].map((w) => w.projectId)).toEqual(['pd'])
    expect(Object.keys(useUnreadStore.getState().byKey)).toEqual(['thread:c-again'])
    detach()
  })

  it('guard: kicked (4001) on the window’s own server: nothing is read again', async () => {
    const detach = await aliceOnTheWindowServer()
    vi.mocked(daemonCliGet).mockClear()
    hostPool.noteSocketClose(KEY, 4001)
    await tick()
    expect(ownReads()).toBe(0)
    expect(Object.keys(useUnreadStore.getState().byKey)).toEqual([])
    detach()
  })

  it('guard: a temporary password (must change it): nothing is read; the new password’s login is read again', async () => {
    const detach = await aliceOnTheWindowServer()
    vi.mocked(daemonCliGet).mockClear()
    useConnectHostStore.getState().setHostToken('b', 'tok-temp', { restricted: true })
    await tick()
    expect(ownReads()).toBe(0)
    own.answers = { 'activity/snapshot': waitsIn('pd'), 'thread/unread': { ok: true, total: 1, waitingTotal: 1, byConversation: [thread('c-new')] } }
    useConnectHostStore.getState().setHostToken('b', 'tok-full', { signIn: true })
    await tick()
    expect(Object.keys(useUnreadStore.getState().byKey)).toEqual(['thread:c-new'])
    detach()
  })

  it('guard: a session that ends with nobody signed in after it sends nothing', async () => {
    const detach = await aliceOnTheWindowServer()
    vi.mocked(daemonCliGet).mockClear()
    const gone = host('', 'alice')
    useConnectHostStore.setState({ hosts: [gone], activeHost: gone, connectionStatus: 'connecting' } as never)
    await tick()
    expect(activityStore(primaryScope()).getState().workspaces.size).toBe(0)
    expect(ownReads()).toBe(0)
    detach()
  })
})

