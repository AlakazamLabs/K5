// Home M2 — the app's pool wired into the real request layer and store.
//
//   - MS52 d / MS36 / MS59: a `daemonCli*` call on a pinned scope for
//     another server that answers 401/403 revives through the pool. With no
//     remembered password: no keychain delete, no CLI token delete, no
//     full-screen overlay; the pool says signin-required.
//   - With a remembered password: ONE login, then ONE replay of the call.
//   - Sign out sends the session token in the Authorization header, never
//     in the URL, and then forgets it in the keychain and the CLI mirror.
//   - MS25: at most 4 requests in flight per server (the pool's own status
//     checks share the cap); one quick retry on a connection-level failure.

import { afterEach, describe, it, expect, beforeEach, vi } from 'vitest'

const h = vi.hoisted(() => {
  const mem = new Map<string, string>()
  const storage = {
    getItem: (k: string) => (mem.has(k) ? (mem.get(k) as string) : null),
    setItem: (k: string, v: string) => void mem.set(k, v),
    removeItem: (k: string) => void mem.delete(k),
    clear: () => mem.clear(),
    key: (i: number) => Array.from(mem.keys())[i] ?? null,
    get length() {
      return mem.size
    },
  }
  ;(globalThis as { localStorage?: unknown }).localStorage = storage
  return { mem, keychain: new Map<string, string>(), invokes: [] as Array<{ cmd: string; args: unknown }> }
})

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    h.invokes.push({ cmd, args })
    switch (cmd) {
      case 'k2_secret_get':
        return h.keychain.get(`${args!.service}:${args!.account}`) ?? null
      case 'k2_secret_set':
        h.keychain.set(`${args!.service}:${args!.account}`, args!.secret as string)
        return null
      case 'k2_secret_delete':
        h.keychain.delete(`${args!.service}:${args!.account}`)
        return null
      default:
        return null
    }
  }),
}))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async () => () => {}),
}))

import { daemonCliGet, remoteCliInflightForTests } from './daemon-cli'
import { backOnline } from './back-online'
import { useToastStore } from '@/stores/toast'
import { resetServerCliForTests, serverCliName } from './server-cli'
import { hostPool, postLogout, signOutOfHost, __resetHostPoolForTests } from './host-pool-instance'
import { scopeForHost, __resetServerScopesForTests } from '@/kessel/server-scope'
import {
  K2_CONNECT_KEYCHAIN_SERVICE,
  K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE,
  useConnectHostStore,
  __resetConnectHostStoreForTests,
  type ConnectHost,
} from '@/stores/connect-host'

const B: ConnectHost = {
  id: 'id-b',
  label: 'Box B',
  hostname: 'b.k2.dev',
  username: 'rosita',
  port: 443,
  secure: true,
  token: 'tok-old',
  remember: true,
  lastConnectedAt: null,
}

function json(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), { status })
}

let loginPosts = 0
let validTokens: Set<string>

beforeEach(async () => {
  h.mem.clear()
  h.keychain.clear()
  h.invokes.length = 0
  loginPosts = 0
  validTokens = new Set()
  __resetConnectHostStoreForTests()
  __resetServerScopesForTests()
  __resetHostPoolForTests()
  useConnectHostStore.getState().addHost(B)
  h.keychain.set(`${K2_CONNECT_KEYCHAIN_SERVICE}:id-b`, 'tok-old')
  // Boot as the app does (ConnectionGate): the pool's checks wait for it.
  await useConnectHostStore.getState().hydrateFromDisk()
  h.invokes.length = 0
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      const u = new URL(url)
      const token = u.searchParams.get('token') ?? ''
      if (u.pathname === '/cli/auth/login') {
        loginPosts += 1
        validTokens.add('tok-new')
        return json(200, { token: 'tok-new', username: 'rosita', expiresAt: '2026-10-07T00:00:00Z', mustChangePassword: false })
      }
      if (!validTokens.has(token)) return json(403, { error: 'Invalid or missing auth token' })
      if (u.pathname === '/cli/auth/whoami') return json(200, { username: 'rosita', owner: false, role: 'member' })
      if (u.pathname === '/cli/agents/list') return json(200, { agents: ['anna'] })
      throw new Error(`unexpected ${init?.method ?? 'GET'} ${url}`)
    }),
  )
})

const DELETES = ['k2_secret_delete', 'connect_cli_token_delete']

describe('a pinned scope’s refused request (MS52 d)', () => {
  it('no remembered password: no delete of any saved login, no overlay, state signin-required', async () => {
    await expect(daemonCliGet(scopeForHost('b.k2.dev'), 'agents/list')).rejects.toThrow('Invalid or missing auth token')
    expect(h.invokes.filter((i) => DELETES.includes(i.cmd))).toEqual([])
    expect(h.keychain.get(`${K2_CONNECT_KEYCHAIN_SERVICE}:id-b`)).toBe('tok-old')
    const s = useConnectHostStore.getState()
    expect(s.pendingSignIn).toBeNull()
    expect(s.recovery).toEqual({ kind: 'connected' })
    expect(hostPool.entry('b.k2.dev')?.auth).toBe('signin-required')
    expect(loginPosts).toBe(0)
  })

  it('a remembered password: one login through the pool, then one replay that succeeds', async () => {
    h.keychain.set(`${K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE}:id-b`, 'pw')
    const out = await daemonCliGet<{ agents: string[] }>(scopeForHost('b.k2.dev'), 'agents/list')
    expect(out).toEqual({ agents: ['anna'] })
    expect(loginPosts).toBe(1)
    expect(useConnectHostStore.getState().hosts[0]!.token).toBe('tok-new')
    expect(hostPool.entry('b.k2.dev')?.auth).toBe('ok')
    expect(h.invokes.filter((i) => DELETES.includes(i.cmd))).toEqual([])
    expect(useConnectHostStore.getState().pendingSignIn).toBeNull()
  })
})

describe('a server that is not the window\'s', () => {
  afterEach(() => resetServerCliForTests())

  it('its check notes the command it reports, for that server alone', async () => {
    resetServerCliForTests()
    validTokens.add('tok-old')
    const answer = globalThis.fetch
    vi.stubGlobal(
      'fetch',
      vi.fn(async (url: string, init?: RequestInit) =>
        new URL(url).pathname === '/boot-status'
          ? json(200, { view: 'full', version: '0.47.7', protocol: 1, phase: 'ready', features: [], cliName: 'cli-b' })
          : answer(url, init),
      ),
    )
    const before = serverCliName({ hostKey: 'local' })
    await hostPool.check('b.k2.dev', { bootOnly: true })
    expect(serverCliName(scopeForHost('b.k2.dev'))).toBe('cli-b')
    expect(serverCliName({ hostKey: 'local' })).toBe(before)
  })
})

describe('request cap and retry (MS25, MS23)', () => {
  it('at most 4 in flight per server; the rest wait their turn', async () => {
    validTokens.add('tok-old')
    let inflight = 0
    let peak = 0
    const releases: Array<() => void> = []
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => {
        inflight += 1
        peak = Math.max(peak, inflight)
        await new Promise<void>((r) => releases.push(r))
        inflight -= 1
        return json(200, { ok: true })
      }),
    )
    const calls = Array.from({ length: 10 }, () => daemonCliGet(scopeForHost('b.k2.dev'), 'agents/list'))
    await vi.waitFor(() => expect(releases).toHaveLength(4))
    expect(remoteCliInflightForTests('b.k2.dev')).toBe(4)
    while (releases.length > 0 || inflight > 0) {
      const r = releases.shift()
      if (!r) {
        await new Promise((x) => setTimeout(x, 0))
        continue
      }
      r()
      await new Promise((x) => setTimeout(x, 0))
      expect(remoteCliInflightForTests('b.k2.dev')).toBeLessThanOrEqual(4)
    }
    await Promise.all(calls)
    expect(peak).toBe(4)
    expect(remoteCliInflightForTests('b.k2.dev')).toBe(0)
  })

  it('one quick retry on a connection-level failure, and only one', async () => {
    validTokens.add('tok-old')
    let n = 0
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => {
        n += 1
        if (n === 1) throw new TypeError('Load failed')
        return json(200, { agents: [] })
      }),
    )
    await expect(daemonCliGet(scopeForHost('b.k2.dev'), 'agents/list')).resolves.toEqual({ agents: [] })
    expect(n).toBe(2)
    n = 0
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => {
        n += 1
        throw new TypeError('Load failed')
      }),
    )
    await expect(daemonCliGet(scopeForHost('b.k2.dev'), 'agents/list')).rejects.toThrow('Load failed')
    expect(n).toBe(2)
  })

  it('the pool’s status check shares the same per-server slots', async () => {
    validTokens.add('tok-old')
    const releases: Array<() => void> = []
    vi.stubGlobal(
      'fetch',
      vi.fn(async (url: string) => {
        await new Promise<void>((r) => releases.push(r))
        // boot-status-views-v1: the pool sends the host's token (`?token=`).
        if (new URL(url).pathname === '/boot-status') return json(200, { phase: 'ready', version: '0.41.6', protocol: 1, instanceId: 'i-b' })
        return json(200, { username: 'rosita', role: 'member', workspaces: [] })
      }),
    )
    const calls = Array.from({ length: 4 }, () => daemonCliGet(scopeForHost('b.k2.dev'), 'agents/list'))
    await vi.waitFor(() => expect(releases).toHaveLength(4))
    const check = hostPool.check('b.k2.dev')
    await new Promise((r) => setTimeout(r, 0))
    // The status check waits for a slot: still 4 requests out.
    expect(releases).toHaveLength(4)
    expect(remoteCliInflightForTests('b.k2.dev')).toBe(4)
    releases.shift()!()
    await vi.waitFor(() => expect(releases).toHaveLength(4))
    while (releases.length > 0) {
      releases.shift()!()
      await new Promise((r) => setTimeout(r, 0))
    }
    await Promise.all(calls)
    const e = await check
    expect(e.reach).toBe('live')
  })
})

describe('sign out of a saved server', () => {
  function capture(status: number) {
    const calls: Array<{ url: string; init: RequestInit }> = []
    vi.stubGlobal(
      'fetch',
      vi.fn(async (url: string, init?: RequestInit) => {
        calls.push({ url, init: init ?? {} })
        return json(status, { success: true })
      }),
    )
    return calls
  }

  it('sends the token in the Authorization header only, then forgets it', async () => {
    const calls = capture(200)
    await signOutOfHost(B)
    expect(calls).toHaveLength(1)
    const { url, init } = calls[0]!
    const u = new URL(url)
    expect(u.pathname).toBe('/cli/auth/logout')
    expect(u.search).toBe('')
    expect(url).not.toContain('tok-old')
    expect(init.method).toBe('POST')
    expect(init.body).toBe('{}')
    const headers = new Headers(init.headers)
    expect(headers.get('Authorization')).toBe('Bearer tok-old')
    expect(headers.get('Content-Type')).toBe('application/json')
    expect(h.keychain.has(`${K2_CONNECT_KEYCHAIN_SERVICE}:id-b`)).toBe(false)
    expect(h.invokes.map((i) => i.cmd)).toContain('connect_cli_token_delete')
  })

  describe('the server isn’t reached', () => {
    const KEY = `${K2_CONNECT_KEYCHAIN_SERVICE}:id-b`
    const said = (): string[] => useToastStore.getState().toasts.map((t) => t.message)
    /** What each try gets, in order; the last one goes on. */
    function answers(...of: Array<number | 'nothing' | (() => Promise<Response>)>) {
      const keys: string[] = []
      vi.stubGlobal(
        'fetch',
        vi.fn(async (_url: string, init?: RequestInit) => {
          keys.push(new Headers(init?.headers).get('Authorization') ?? '')
          const next = of.length > 1 ? of.shift()! : of[0]
          if (next === 'nothing') throw new TypeError('Load failed')
          return typeof next === 'number' ? json(next, {}) : next()
        }),
      )
      return keys
    }
    beforeEach(() => {
      vi.useFakeTimers()
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      useToastStore.setState({ toasts: [] })
    })
    afterEach(async () => {
      ;(await import('./owed-sign-outs')).resetOwedSignOutsForTests()
      vi.useRealTimers()
      vi.restoreAllMocks()
    })

    it('says so, tries again until it is heard, and says that too', async () => {
      const keys = answers('nothing', 502, 200)
      await signOutOfHost(B)
      expect(said()).toHaveLength(1)
      expect(said()[0]).toContain('Signed out on this computer. Box B couldn’t be reached')
      await vi.advanceTimersByTimeAsync(5_000)
      expect(keys).toHaveLength(2)
      await vi.advanceTimersByTimeAsync(15_000)
      expect(keys).toEqual(['Bearer tok-old', 'Bearer tok-old', 'Bearer tok-old'])
      expect(said().at(-1)).toBe('Box B has signed you out too.')
      await vi.advanceTimersByTimeAsync(3_600_000)
      expect(keys).toHaveLength(3)
    })

    it.each([401, 403, 404])('%i: it doesn’t know the session any more: nothing more is sent', async (status) => {
      const keys = answers(status)
      await signOutOfHost(B)
      await vi.advanceTimersByTimeAsync(3_600_000)
      expect([keys.length, said()]).toEqual([1, []])
    })

    it('never faster than every few minutes in the long run', async () => {
      const keys = answers('nothing')
      await signOutOfHost(B)
      await vi.advanceTimersByTimeAsync(3_600_000)
      expect(keys.length).toBeGreaterThan(10)
      expect(keys.length).toBeLessThan(30)
      expect(said().filter((m) => m.includes('couldn’t be reached')).length).toBeLessThan(2)
    })

    it('the network is back: tried at once', async () => {
      const keys = answers('nothing', 200)
      await signOutOfHost(B)
      backOnline()
      await vi.advanceTimersByTimeAsync(0)
      expect(keys).toHaveLength(2)
    })

    it('the key has left the keychain before the server is asked, and a newer sign-in’s stays there', async () => {
      let atFirst: boolean | null = null
      answers(async () => {
        atFirst = h.keychain.has(KEY)
        h.keychain.set(KEY, 'tok-newer')
        throw new TypeError('Load failed')
      }, 200)
      await signOutOfHost(B)
      expect(atFirst).toBe(false)
      await vi.advanceTimersByTimeAsync(10_000)
      expect(h.keychain.get(KEY)).toBe('tok-newer')
      expect(JSON.stringify([...h.mem, ...h.keychain])).not.toContain('tok-old')
    })
  })

  it('postLogout keeps the caller’s options and sends no Authorization without a token', async () => {
    const calls = capture(200)
    const signal = new AbortController().signal
    await postLogout('https://b.k2.dev', '', { signal, credentials: 'include', headers: { 'X-K2-Client': 'web' } })
    expect(calls).toHaveLength(1)
    const { url, init } = calls[0]!
    expect(url).toBe('https://b.k2.dev/cli/auth/logout')
    expect(init.signal).toBe(signal)
    expect(init.credentials).toBe('include')
    const headers = new Headers(init.headers)
    expect(headers.get('X-K2-Client')).toBe('web')
    expect(headers.has('Authorization')).toBe(false)
  })
})
