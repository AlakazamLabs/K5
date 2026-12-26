// What a server said to one login is never shown to another (host-pool.ts):
// another login, a refreshed session or a sign-out clears that server's
// role, presence, activity and active ids at once, and an answer begun
// under the old session is dropped when it lands, whatever it holds.

import { beforeEach, describe, expect, it } from 'vitest'
import { createHostPool, type HostPool } from './host-pool'
import { createLoginCoordinator, type CoordStorage } from './host-login-coord'
import type { ConnectHost } from '@/stores/connect-host'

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
const BASE = `https://${KEY}`
const waiting = [{ workspaceId: 'rb', status: 'permission', display: 'waiting', counts: { waiting: 1 } }]

function json(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), { status })
}

/** A deferred: the summary an old login asked for, still on its way. */
function later<T>(): { p: Promise<T>; resolve: (v: T) => void } {
  let resolve!: (v: T) => void
  const p = new Promise<T>((r) => (resolve = r))
  return { p, resolve }
}

let hosts: ConnectHost[]
let pool: HostPool
let up: boolean
/** The next summary is held until released (null: answered at once). */
let holdSummary: ReturnType<typeof later<Response>> | null
let sessions: string[]

const host = (token: string): ConnectHost =>
  ({ id: 'b', label: 'Box B', hostname: KEY, port: 443, secure: true, username: 'alice', token, remember: false, lastConnectedAt: null }) as ConnectHost

beforeEach(() => {
  hosts = [host('tok-alice')]
  up = true
  holdSummary = null
  sessions = []
  pool = createHostPool({
    hosts: () => hosts,
    windowHostKey: () => 'local',
    localCreds: async () => {
      throw new Error('no local daemon here')
    },
    http: async (_key, url) => {
      if (!up) throw new TypeError('Load failed')
      const u = new URL(url)
      const token = u.searchParams.get('token') ?? ''
      if (u.pathname === '/cli/auth/whoami') return json(200, { username: token.slice(4), owner: false, role: 'member', mustChangePassword: false })
      if (u.pathname === '/cli/presence/summary') {
        if (holdSummary) return holdSummary.p
        return json(200, { workspaces: [{ workspaceId: 'rb', handle: 'bee', name: 'Bee', path: '/w/bee', count: 0, people: [] }], agentActivity: waiting })
      }
      throw new Error(`unexpected ${url}`)
    },
    bootStatus: async () => (up ? { version: '0.47.7', protocol: 1, phase: 'ready', instanceId: 'b', features: [] } : null),
    resolvePassword: async () => null,
    login: async () => ({ ok: false, kind: 'auth', reason: 'no' }),
    dropSessionInMemory: () => {},
    coord: createLoginCoordinator({ storage: new MemStorage(), now: () => 1, windowId: 'w', settle: async () => {} }),
    noteVersion: () => {},
    activate: async () => {},
    now: () => 1_000,
  })
  pool.onSessionChange((k) => sessions.push(k))
})

const entry = () => pool.entry(KEY)
const loginFacts = () => {
  const e = entry()
  return { role: e?.role ?? null, presence: e?.presence ?? null, activity: e?.activity ?? null, activeProjectIds: e?.activeProjectIds ?? null }
}
const NONE = { role: null, presence: null, activity: null, activeProjectIds: null }

describe('the pool: one login’s answers are never another’s', () => {
  it('guard: another login on the server (Alice, then Bob): her role, presence and activity go at once, before any answer', async () => {
    await pool.check(KEY)
    expect(entry()?.activity).toEqual(waiting)
    expect(entry()?.role).toBe('member')
    hosts = [host('tok-bob')]
    pool.syncLogins()
    expect(loginFacts()).toEqual(NONE)
    expect(sessions).toEqual([KEY])
    // Bob's own check fills it again, for him.
    await pool.check(KEY)
    expect(entry()?.activity).toEqual(waiting)
  })

  it('guard: Bob signs in while the server is offline: what it last said to Alice is gone, nothing kept for him', async () => {
    await pool.check(KEY)
    up = false
    await pool.check(KEY)
    expect(entry()?.reach).toBe('offline')
    expect(entry()?.activity).toEqual(waiting)
    hosts = [host('tok-bob')]
    pool.syncLogins()
    expect(loginFacts()).toEqual(NONE)
  })

  it('guard: a refreshed session (another window’s login) clears the old one’s facts too', async () => {
    await pool.check(KEY)
    pool.noteSessionRefreshed(KEY)
    expect(loginFacts()).toEqual(NONE)
    expect(entry()?.auth).toBe('ok')
  })

  it('guard: a summary asked for by Alice that lands after she signed out is dropped', async () => {
    holdSummary = later<Response>()
    const checking = pool.check(KEY)
    await new Promise((r) => setTimeout(r, 0))
    hosts = [host('')]
    pool.noteSignedOut(KEY)
    holdSummary.resolve(json(200, { workspaces: [], agentActivity: waiting }))
    await checking
    expect(loginFacts()).toEqual(NONE)
    expect(entry()?.auth).not.toBe('ok')
  })

  it('guard: a summary asked for by Alice that lands after Bob signed in is dropped; Bob’s own answer counts', async () => {
    holdSummary = later<Response>()
    const checking = pool.check(KEY)
    await new Promise((r) => setTimeout(r, 0))
    hosts = [host('tok-bob')]
    pool.syncLogins()
    const alices = holdSummary
    holdSummary = null
    alices.resolve(json(200, { workspaces: [], agentActivity: waiting }))
    await checking
    expect(loginFacts()).toEqual(NONE)
    await pool.check(KEY)
    expect(entry()?.activity).toEqual(waiting)
  })

  it('guard: the same login checked again starts no new session (no flicker)', async () => {
    await pool.check(KEY)
    pool.syncLogins()
    await pool.check(KEY)
    expect(sessions).toEqual([])
    expect(entry()?.activity).toEqual(waiting)
  })
})

describe('the pool: when the last word about activity came', () => {
  it('guard: the summary sets it; a /boot-status answer (boot-only, or a server starting) never does', async () => {
    await pool.check(KEY)
    const first = entry()?.activityAt
    expect(first).toBe(1_000)
    // Boot-only checks and a starting server answer /boot-status only.
    await pool.check(KEY, { bootOnly: true })
    expect(entry()?.activityAt).toBe(first)
    expect(entry()?.boot?.at).toBe(1_000)
  })

  it('guard: it goes with the activity (a new session, a sign-out)', async () => {
    await pool.check(KEY)
    hosts = [host('tok-bob')]
    pool.syncLogins()
    expect(entry()?.activityAt ?? null).toBeNull()
  })
})
