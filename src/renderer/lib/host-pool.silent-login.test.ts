// A silent sign-in (the saved name and password signing in again by itself)
// is the same person, bound to that request: the session it began in, and
// the fingerprint of the very token it brought (host-pool.ts). It clears
// nothing, so a kept needs-you survives a bad line. Anything else that
// stores a token (a person signing in by hand, under any name; another
// window's person; a sign-out) starts a new session at once.

import { beforeEach, describe, expect, it } from 'vitest'
import { createHostPool, type HostPool } from './host-pool'
import { createLoginCoordinator, type CoordStorage, type LoginCoordinator } from './host-login-coord'
import { createHostSessionSync, type HostSessionEvent, type HostSessionSync } from './host-session-sync'
import type { ConnectHost, LoginResult } from '@/stores/connect-host'
import { homeNeedsYouNames } from '@/components/Home/home-needs-you'

class MemStorage implements CoordStorage {
  map = new Map<string, string>()
  getItem(k: string): string | null {
    return this.map.get(k) ?? null
  }
  setItem(k: string, v: string): void {
    this.map.set(k, v)
  }
  removeItem(k: string): void {
    this.map.delete(k)
  }
}

const KEY = 'b.example.k2.dev'
const waiting = [{ workspaceId: 'rb', status: 'permission', display: 'waiting', live: true, busy: false, counts: { working: 0, monitoring: 0, waiting: 1, unverifiable: 0, idle: 0 } }]
const json = (status: number, body: unknown): Response => new Response(JSON.stringify(body), { status })
const host = (token: string, username = 'alice'): ConnectHost =>
  ({ id: 'b', label: 'Box B', hostname: KEY, port: 443, secure: true, username, token, remember: true, lastConnectedAt: null }) as ConnectHost

interface Win {
  hosts: ConnectHost[]
  pool: HostPool
  coord: LoginCoordinator
  sync: HostSessionSync
  sessions: string[]
  /** The line drops whoami and the summary (no answer at all). */
  down: boolean
  /** The next automatic sign-in's result, held until released. */
  loginGate: ((r: LoginResult) => void) | null
}
let windows: Win[]
let now: number
/** The server's live sessions, and how its next sign-in with the saved
 *  password goes: it mints a token, refuses, or waits for the test. */
let valid: Set<string>
let loginMode: 'mint' | 'refuse' | 'gate'
let minted: number
/** The keychain every window shares. */
let keychain: string | null

function makeWindow(id: string, hosts: ConnectHost[]): Win {
  const w = { hosts, sessions: [], down: false, loginGate: null } as unknown as Win
  w.coord = createLoginCoordinator({ storage: new MemStorage(), now: () => now, windowId: id, settle: async () => {} })
  w.pool = createHostPool({
    hosts: () => w.hosts,
    windowHostKey: () => 'local',
    localCreds: async () => {
      throw new Error('no local daemon here')
    },
    http: async (_key, url) => {
      if (w.down) throw new TypeError('Load failed')
      const path = new URL(url).pathname
      const token = new URL(url).searchParams.get('token') ?? ''
      if (path === '/cli/auth/whoami') {
        if (!valid.has(token)) return json(401, { error: 'expired' })
        return json(200, { username: 'alice', owner: false, role: 'member', mustChangePassword: false })
      }
      if (path === '/cli/presence/summary') return json(200, { workspaces: [{ workspaceId: 'rb', handle: 'bee', name: 'Bee', path: '/w/bee', count: 0, people: [] }], agentActivity: waiting })
      throw new Error(`unexpected ${url}`)
    },
    bootStatus: async () => (w.down ? null : { version: '0.47.7', protocol: 1, phase: 'ready', instanceId: 'b', features: ['activity-live-busy'] }),
    resolvePassword: async () => 'pw',
    // loginToHost with the saved password, as a revival does: a silent
    // sign-in that stores its token, then announces it.
    login: async () => {
      if (loginMode === 'gate') return new Promise<LoginResult>((r) => (w.loginGate = r))
      if (loginMode === 'refuse') return { ok: false, kind: 'auth', reason: 'Invalid username or password.' }
      const token = `tok-new-${++minted}`
      valid.add(token)
      const id = w.pool.beginSilentLogin(KEY)
      storeToken(w, token, true)
      w.pool.endSilentLogin(KEY, id)
      keychain = token
      w.sync.loginLanded({ host: w.hosts[0]!, token, mustChangePassword: false, silent: true })
      return { ok: true, token, mustChangePassword: false }
    },
    // The real thing: the token goes from the saved list in memory (the
    // saved list's change reaches the pool, as the app's subscription does).
    dropSessionInMemory: () => storeToken(w, '', false),
    coord: w.coord,
    noteVersion: () => {},
    activate: async () => {},
    now: () => now,
  })
  w.pool.syncLogins()
  w.pool.onSessionChange((k) => w.sessions.push(k))
  w.sync = createHostSessionSync({
    windowId: id,
    emit: async (_e, payload) => {
      await Promise.all(windows.map((x) => x.sync.apply(payload as HostSessionEvent)))
    },
    listen: async () => () => {},
    hosts: () => w.hosts,
    windowHostKey: () => 'local',
    resolveToken: async () => keychain,
    setHostToken: (_id, token, opts) => storeToken(w, token, opts?.silent === true),
    dropSessionInMemory: () => storeToken(w, '', false),
    coord: w.coord,
    pool: w.pool,
  })
  windows.push(w)
  return w
}

/** What `setHostToken` does: whose the token is first, then the list. */
function storeToken(w: Win, token: string, silent: boolean): void {
  if (silent) w.pool.noteSilentToken(KEY, token)
  w.hosts = [{ ...w.hosts[0]!, token }]
  w.pool.syncLogins()
}

/** A silent sign-in landing in `w` with `token` (loginToHost, revival). */
function silentSignIn(w: Win, token: string): void {
  valid.add(token)
  const id = w.pool.beginSilentLogin(KEY)
  storeToken(w, token, true)
  w.pool.endSilentLogin(KEY, id)
  keychain = token
  w.sync.loginLanded({ host: w.hosts[0]!, token, mustChangePassword: false, silent: true })
}

/** A person signing in by hand in `w` (loginToHost, not a revival). */
function byHand(w: Win, token: string, username: string): void {
  valid.add(token)
  w.hosts = [{ ...w.hosts[0]!, username }]
  storeToken(w, token, false)
  keychain = token
  w.sync.loginLanded({ host: w.hosts[0]!, token, mustChangePassword: false })
}

const named = (w: Win): string =>
  homeNeedsYouNames({
    homes: [{ id: 'g1', name: 'Bakery', rows: [{ address: `bee::${KEY}`, workspaceId: 'rb', label: 'Bee' }] }],
    selectedId: 'g1',
    connect: { activeHost: 'local', hosts: w.hosts, connectionStatus: 'connected' },
    projects: [],
    activity: { supported: true, instanceId: null, seq: 0, skewMs: 0, rows: new Map(), workspaces: new Map(), unseenDone: new Map() },
    entries: w.pool.store.getState().entries,
    rooms: {},
    grok: {},
    unread: { byKey: {} },
    now,
  } as never).join(', ')

const tick = (): Promise<void> => new Promise((r) => setTimeout(r, 0))

beforeEach(() => {
  windows = []
  now = 1_000_000
  keychain = null
  valid = new Set(['tok-0', 'tok-alice', 'tok-start'])
  loginMode = 'mint'
  minted = 0
})

describe('a silent sign-in is the same person', () => {
  it('guard: ten silent tokens in a row on a bad line: nothing is cleared, the mark stays named', async () => {
    const w = makeWindow('w1', [host('tok-0')])
    await w.pool.check(KEY)
    expect(named(w)).toBe('Bee')
    for (let i = 1; i <= 10; i++) {
      now += 60_000
      w.down = i % 2 === 0
      silentSignIn(w, `tok-${i}`)
      await w.pool.check(KEY)
      expect(named(w), `silent token ${i}`).toBe('Bee')
    }
    expect(w.sessions).toEqual([])
  })

  it('guard: Bob signs in by hand while Alice’s silent sign-in is on its way: a new session, and hers changes nothing back', async () => {
    const w = makeWindow('w1', [host('tok-alice')])
    await w.pool.check(KEY)
    const alices = w.pool.beginSilentLogin(KEY)
    byHand(w, 'tok-bob', 'bob')
    expect(named(w)).toBe('')
    expect(w.sessions).toContain(KEY)
    const ended = w.sessions.length
    // Alice's silent one lands afterwards: begun in the old session, so its
    // token is nobody's same person here.
    storeToken(w, 'tok-alice-2', true)
    w.pool.endSilentLogin(KEY, alices)
    expect(named(w)).toBe('')
    expect(w.sessions.length).toBe(ended + 1)
  })

  it('guard: a cold start with a token already there: a silent sign-in keeps everything, a sign-in by hand clears it', async () => {
    const w = makeWindow('w1', [host('tok-start')])
    await w.pool.check(KEY)
    silentSignIn(w, 'tok-start-2')
    expect(named(w)).toBe('Bee')
    byHand(w, 'tok-alice-again', 'alice')
    expect(named(w)).toBe('')
  })

  it('guard: two windows: one’s silent sign-in keeps the other’s marks; a person’s sign-in in one clears the other’s', async () => {
    const w1 = makeWindow('w1', [host('tok-0')])
    const w2 = makeWindow('w2', [host('tok-0')])
    await w1.pool.check(KEY)
    await w2.pool.check(KEY)
    silentSignIn(w1, 'tok-1')
    await tick()
    expect(w2.hosts[0]!.token).toBe('tok-1')
    expect(named(w2)).toBe('Bee')
    expect(w2.sessions).toEqual([])
    byHand(w1, 'tok-bob', 'bob')
    await tick()
    expect(w2.hosts[0]!.token).toBe('tok-bob')
    expect(named(w2)).toBe('')
    expect(w2.sessions).toContain(KEY)
  })

  it('guard: the server asks for a new password on a silent sign-in while Bob’s own sign-in has just landed: Bob isn’t blocked', async () => {
    loginMode = 'gate'
    const w = makeWindow('w1', [host('')])
    w.pool.syncLogins()
    const signingIn = w.pool.revive(KEY)
    await tick()
    await tick()
    byHand(w, 'tok-bob', 'bob')
    w.loginGate?.({ ok: true, token: 'tok-alice-temp', mustChangePassword: true })
    expect(await signingIn).toBe('not-applicable')
    expect(w.coord.block(KEY)).toBeNull()
    expect(w.pool.entry(KEY)?.auth).not.toBe('rotate-required')
  })
})

describe('an expired token, through the real path (401 → revive → the saved password)', () => {
  it('guard: revived silently: the same session, the mark still named, the new token held', async () => {
    const w = makeWindow('w1', [host('tok-0')])
    await w.pool.check(KEY)
    expect(named(w)).toBe('Bee')
    valid.delete('tok-0')
    await w.pool.check(KEY)
    expect(w.hosts[0]!.token).toBe('tok-new-1')
    expect(w.sessions).toEqual([])
    expect(named(w)).toBe('Bee')
  })

  it('guard: the saved password refused: the session ends, everything of it clears', async () => {
    const w = makeWindow('w1', [host('tok-0')])
    await w.pool.check(KEY)
    valid.delete('tok-0')
    loginMode = 'refuse'
    await w.pool.check(KEY)
    expect(w.hosts[0]!.token).toBe('')
    expect(w.sessions).toEqual([KEY])
    expect(named(w)).toBe('')
  })

  it('guard: a kick ends it at once', async () => {
    const w = makeWindow('w1', [host('tok-0')])
    await w.pool.check(KEY)
    w.pool.noteSocketClose(KEY, 4001)
    expect(w.sessions).toContain(KEY)
    expect(named(w)).toBe('')
  })
})

describe('a silent sign-in’s binding', () => {
  it('guard: the saved name edited from Alice to Bob while it runs: its token is nobody’s same person', async () => {
    const w = makeWindow('w1', [host('tok-0')])
    await w.pool.check(KEY)
    const id = w.pool.beginSilentLogin(KEY)
    w.hosts = [{ ...w.hosts[0]!, username: 'bob' }]
    storeToken(w, 'tok-bob-1', true)
    w.pool.endSilentLogin(KEY, id)
    expect(named(w)).toBe('')
    expect(w.sessions).toEqual([KEY])
  })

  it('guard: each one ends its own: one begun before a session change ending later leaves the newer one standing', async () => {
    const w = makeWindow('w1', [host('tok-0')])
    await w.pool.check(KEY)
    const older = w.pool.beginSilentLogin(KEY)
    byHand(w, 'tok-alice-2', 'alice')
    await w.pool.check(KEY)
    const newer = w.pool.beginSilentLogin(KEY)
    w.pool.endSilentLogin(KEY, older)
    storeToken(w, 'tok-alice-3', true)
    w.pool.endSilentLogin(KEY, newer)
    const ended = w.sessions.length
    expect(named(w)).toBe('Bee')
    storeToken(w, 'tok-alice-4', false)
    expect(w.sessions.length).toBe(ended + 1)
  })
})
