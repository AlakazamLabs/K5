// @vitest-environment jsdom
//
// The app's one loop for Home's servers (home-room.ts' ServerStatusPoll):
// Home's own check, its revive and its saved password included, on every
// page of the main window: at Home's pace in front of Home, once a minute
// elsewhere. Through the real pool, the real saved logins and the real
// login coordinator; the servers and the keychain faked at the edge.

import { act, renderHook } from '@testing-library/react'
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'

const win = vi.hoisted(() => ({ label: 'main' }))
const keychain = vi.hoisted(() => ({ password: 'alice-pw' as string | null }))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => (cmd === 'k2_secret_get' ? keychain.password : null)),
}))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: win.label }) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => ({})),
  daemonCliPost: vi.fn(async () => ({})),
  withHostCliSlot: async <T,>(_scope: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))

const B = 'b.example.k2.dev'
const server = vi.hoisted(() => ({ live: new Set<string>(), password: 'alice-pw', asked: [] as string[], logins: 0, activity: [] as unknown[] }))
const fetchMock = vi.fn(async (input: string, init?: RequestInit) => {
  const u = new URL(input)
  const token = u.searchParams.get('token') ?? ''
  server.asked.push(u.pathname)
  if (u.pathname === '/boot-status') return new Response(JSON.stringify({ version: '0.47.7', protocol: 1, phase: 'ready', instanceId: u.hostname, features: [] }), { status: 200 })
  if (u.pathname === '/cli/auth/login') {
    server.logins += 1
    const body = JSON.parse(String(init?.body ?? '{}')) as { password?: string }
    if (body.password !== server.password) return new Response(JSON.stringify({ error: 'invalid username or password' }), { status: 401 })
    server.live.add('tok-new')
    return new Response(JSON.stringify({ token: 'tok-new', mustChangePassword: false }), { status: 200 })
  }
  if (u.pathname === '/cli/auth/whoami') {
    if (!server.live.has(token)) return new Response(JSON.stringify({ error: 'expired' }), { status: 401 })
    return new Response(JSON.stringify({ username: 'alice', owner: false, role: 'member', mustChangePassword: false }), { status: 200 })
  }
  if (u.pathname === '/cli/presence/summary') return new Response(JSON.stringify({ workspaces: [], agentActivity: server.activity }), { status: 200 })
  if (u.pathname === '/cli/settings/get') return new Response('{}', { status: 200 })
  throw new Error(`unexpected fetch ${input}`)
})
vi.stubGlobal('fetch', fetchMock)
afterAll(() => vi.unstubAllGlobals())

import { hostPool } from '@/lib/host-pool-instance'
import { loginCoordinator } from '@/lib/host-login-coord'
import { __resetAutoSignInForTests } from '@/lib/auto-sign-in'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { useHomesStore } from '@/stores/homes'
import { usePageViewStore } from '@/stores/page-view'
import { useSettingsStore } from '@/stores/settings'
import { useHomeGroupsStatusPoll } from '@/components/Home/home-room'
import { useStalledAgents } from './stalled-agents'
import { AWAY_POLL_MS } from './pace'
import { HOME_POLL_MS } from '@/lib/home-status'

const hostB = (token: string, remember = true): ConnectHost =>
  ({ id: 'b', label: 'Box B', hostname: B, port: 443, secure: true, username: 'alice', token, remember, lastConnectedAt: null }) as ConnectHost

/** Let the pool's requests and their answers run. */
async function settle(): Promise<void> {
  for (let i = 0; i < 30; i++) await Promise.resolve()
}
async function pass(ms: number): Promise<void> {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms)
    await settle()
  })
}
const asks = () => server.asked.filter((p) => p === '/boot-status').length
/** Wait, with real turns of the event loop, until each server's answer has
 *  landed in the pool (at or after `since`, a Date.now(), when given). The
 *  pool reads its answers with res.text()/res.json(), which fake timers and
 *  settle()'s microtask turns don't move: on a busy machine a pass can end
 *  before they land. Fails loudly when an answer never comes. */
async function landed(keys: readonly string[], since?: number): Promise<void> {
  const open = () => keys.filter((k) => {
    const at = hostPool.entry(k)?.checkedAt
    return at == null || (since !== undefined && at < since)
  })
  for (let i = 0; i < 500 && open().length > 0; i++) {
    await act(async () => { await new Promise((r) => setImmediate(r)) })
  }
  expect(open(), 'the pool has these servers\' answers').toEqual([])
}
/** The first round, with the login coordinator's own short waits. */
const FIRST = 1_000

beforeAll(async () => {
  // The saved logins have been read from the keychain.
  await useConnectHostStore.getState().hydrateFromDisk().catch(() => {})
})

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval'] })
  win.label = 'main'
  keychain.password = 'alice-pw'
  server.live = new Set(['tok-alice'])
  server.password = 'alice-pw'
  server.asked = []
  server.logins = 0
  server.activity = []
  localStorage.clear()
  __resetAutoSignInForTests()
  loginCoordinator.clearBlock(B)
  useConnectHostStore.setState({ activeHost: 'local', hosts: [hostB('tok-alice')], restrictedHosts: [], connectionStatus: 'connected' } as never)
  hostPool.syncLogins()
  useHomesStore.setState({ homes: [{ id: 'g1', name: 'Studio', rows: [{ address: `bee::${B}`, workspaceId: 'rb', label: 'Bee' }] }], selectedId: 'g1' } as never)
  usePageViewStore.setState({ page: 'agents' } as never)
  useSettingsStore.setState({ settingsOpen: false } as never)
})
afterEach(async () => {
  // Let what is still on its way finish before the next test.
  await vi.advanceTimersByTimeAsync(10_000)
  vi.useRealTimers()
})

describe('the app’s one loop for Home’s servers', () => {
  it('guard: cold start on the Agents page: a server in Home with no token but a remembered password is asked, and signed in, in the first round', async () => {
    useConnectHostStore.setState({ hosts: [hostB('')] } as never)
    hostPool.syncLogins()
    const { unmount } = renderHook(() => useHomeGroupsStatusPoll())
    await pass(FIRST)
    expect(server.logins).toBe(1)
    expect(useConnectHostStore.getState().hosts[0]!.token).toBe('tok-new')
    unmount()
  })

  it('guard: Home with rows only on other servers: the window’s own server is asked first (which server it is), and theirs show after the first round', async () => {
    const own = { id: 'w', label: 'Box W', hostname: 'w.example.k2.dev', port: 443, secure: true, username: 'alice', token: 'tok-w', remember: false, lastConnectedAt: null } as ConnectHost
    useConnectHostStore.setState({ activeHost: own, hosts: [own, hostB('tok-alice')] } as never)
    hostPool.syncLogins()
    fetchMock.mockClear()
    server.activity = [{ workspaceId: 'rb', status: 'permission', display: 'waiting', counts: { waiting: 1 }, live: true, busy: false }]
    const poll = renderHook(() => useHomeGroupsStatusPoll())
    const list = renderHook(() => useStalledAgents())
    await pass(FIRST)
    expect(fetchMock.mock.calls.map(([u]) => new URL(String(u))).find((u) => u.pathname === '/boot-status')?.hostname).toBe('w.example.k2.dev')
    expect(list.result.current.map((a) => a.key)).toEqual([`${B}|rb`])
    list.unmount()
    poll.unmount()
  })

  it('guard: a block from the login coordinator (signed out on purpose, a kick) stops that sign-in', async () => {
    for (const reason of ['signed-out', 'kicked'] as const) {
      useConnectHostStore.setState({ hosts: [hostB('')] } as never)
      hostPool.syncLogins()
      loginCoordinator.setBlock(B, reason)
      const { unmount } = renderHook(() => useHomeGroupsStatusPoll())
      await pass(3 * AWAY_POLL_MS)
      expect(server.logins, reason).toBe(0)
      unmount()
      loginCoordinator.clearBlock(B)
    }
  })

  it('guard: a wrong saved password is tried once, not every minute', async () => {
    server.live = new Set()
    server.password = 'changed'
    const { unmount } = renderHook(() => useHomeGroupsStatusPoll())
    await pass(5 * AWAY_POLL_MS)
    expect(server.logins).toBe(1)
    unmount()
  })

  it('guard: away from Home once a minute; with Home in front at Home’s pace', async () => {
    const t0 = Date.now()
    const { unmount } = renderHook(() => useHomeGroupsStatusPoll())
    await pass(FIRST)
    await landed(['local', B], t0)
    expect(asks()).toBe(1)
    await pass(AWAY_POLL_MS - 2 * FIRST)
    expect(asks()).toBe(1)
    let since = Date.now()
    await pass(2 * FIRST)
    await landed([B], since)
    expect(asks()).toBe(2)
    act(() => usePageViewStore.setState({ page: 'home' } as never))
    await pass(FIRST)
    const front = asks()
    since = Date.now()
    await pass(HOME_POLL_MS)
    await landed([B], since)
    expect(asks()).toBe(front + 1)
    unmount()
  })

  it('guard: Home and back within half a pace asks nothing new; a login landing asks at once', async () => {
    const t0 = Date.now()
    const { unmount } = renderHook(() => useHomeGroupsStatusPoll())
    await pass(FIRST)
    await landed(['local', B], t0)
    const first = asks()
    act(() => usePageViewStore.setState({ page: 'home' } as never))
    await pass(FIRST)
    act(() => usePageViewStore.setState({ page: 'agents' } as never))
    await pass(FIRST)
    expect(asks()).toBe(first)
    const since = Date.now()
    act(() => useConnectHostStore.setState({ hosts: [hostB('tok-alice-2')] } as never))
    await pass(FIRST)
    await landed([B], since)
    expect(asks()).toBeGreaterThan(first)
    unmount()
  })

  it('guard: the window’s own login has ended: nobody is asked, also in the background; a login back, it asks again', async () => {
    const own = { id: 'w', label: 'Box W', hostname: 'w.example.k2.dev', port: 443, secure: true, username: 'alice', token: '', remember: false, lastConnectedAt: null } as ConnectHost
    useConnectHostStore.setState({ activeHost: own, hosts: [own, hostB('tok-alice')] } as never)
    const { unmount } = renderHook(() => useHomeGroupsStatusPoll())
    await pass(3 * AWAY_POLL_MS)
    expect(asks()).toBe(0)
    act(() => useConnectHostStore.setState({ activeHost: { ...own, token: 'tok-w' }, hosts: [{ ...own, token: 'tok-w' }, hostB('tok-alice')] } as never))
    await pass(FIRST)
    expect(asks()).toBeGreaterThan(0)
    unmount()
  })

  it('guard: never while the window is hidden', async () => {
    const vis = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden')
    const { unmount } = renderHook(() => useHomeGroupsStatusPoll())
    await pass(3 * AWAY_POLL_MS)
    expect(asks()).toBe(0)
    vis.mockRestore()
    unmount()
  })

  it('guard: away from Home only the main window asks; another window asks only with Home in front', async () => {
    win.label = 'focus-1'
    const { unmount } = renderHook(() => useHomeGroupsStatusPoll())
    await pass(2 * AWAY_POLL_MS)
    expect(asks()).toBe(0)
    const t0 = Date.now()
    act(() => usePageViewStore.setState({ page: 'home' } as never))
    await pass(FIRST)
    await landed(['local', B], t0)
    expect(asks()).toBe(1)
    unmount()
  })

  it('guard: the same check as with Home in front (a live call there is treated exactly as Home treats it)', async () => {
    const check = vi.spyOn(hostPool, 'check')
    const t0 = Date.now()
    const { unmount } = renderHook(() => useHomeGroupsStatusPoll())
    await pass(FIRST)
    await landed(['local', B], t0)
    const away = check.mock.calls.map((c) => [c[0], c[1]])
    act(() => usePageViewStore.setState({ page: 'home' } as never))
    // Asked again at Home's pace (just asked: not at once).
    await pass(HOME_POLL_MS)
    const front = check.mock.calls.slice(away.length).map((c) => [c[0], c[1]])
    expect(away).toEqual([
      ['local', { bootOnly: true }],
      [B, { bootOnly: false }],
    ])
    expect(front).toEqual(away)
    check.mockRestore()
    unmount()
  })
})
