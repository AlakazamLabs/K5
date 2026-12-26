// The pool's work is for the session it began in (host-pool.ts): a whoami,
// a revive, an automatic sign-in, a role re-read or a check still on its way
// when the session ends (a sign-out, another login, the server forgotten or
// re-keyed) writes nothing, saves nothing on the host, signs nobody in and
// drops nobody's token.

import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createHostPool, type HostPool } from './host-pool'
import { createLoginCoordinator, type CoordStorage } from './host-login-coord'
import type { ConnectHost, LoginResult } from '@/stores/connect-host'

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
const json = (status: number, body: unknown): Response => new Response(JSON.stringify(body), { status })

/** Requests the line holds until released, by path. */
let gates: Map<string, Array<(r: Response) => void>>
let hold: Set<string>
let hosts: ConnectHost[]
let pool: HostPool
let sessions: string[]
let logins: number
let loginGate: ((r: LoginResult) => void) | null
const noteRole = vi.fn()
const dropSessionInMemory = vi.fn()

const host = (token: string, username = 'alice', id = 'b'): ConnectHost =>
  ({ id, label: 'Box B', hostname: KEY, port: 443, secure: true, username, token, remember: true, lastConnectedAt: null }) as ConnectHost

function release(path: string, r: Response): void {
  const list = gates.get(path) ?? []
  const next = list.shift()
  if (!next) throw new Error(`nothing held on ${path}`)
  next(r)
}
const tick = (): Promise<void> => new Promise((r) => setTimeout(r, 0))

beforeEach(() => {
  gates = new Map()
  hold = new Set()
  hosts = [host('tok-alice')]
  sessions = []
  logins = 0
  loginGate = null
  noteRole.mockReset()
  dropSessionInMemory.mockReset()
  pool = createHostPool({
    hosts: () => hosts,
    windowHostKey: () => 'local',
    localCreds: async () => {
      throw new Error('no local daemon here')
    },
    http: async (_key, url) => {
      const path = new URL(url).pathname
      if (hold.has(path)) return new Promise<Response>((r) => gates.set(path, [...(gates.get(path) ?? []), r]))
      if (path === '/cli/auth/whoami') return json(200, { username: 'alice', owner: false, role: 'member', mustChangePassword: false })
      if (path === '/cli/presence/summary') return json(200, { workspaces: [], agentActivity: [{ workspaceId: 'rb', status: 'permission', display: 'waiting', counts: { waiting: 1 } }] })
      throw new Error(`unexpected ${url}`)
    },
    bootStatus: async () => ({ version: '0.47.7', protocol: 1, phase: 'ready', instanceId: 'b', features: [] }),
    resolvePassword: async () => 'pw',
    login: async () => {
      logins += 1
      return new Promise<LoginResult>((r) => (loginGate = r))
    },
    dropSessionInMemory,
    coord: createLoginCoordinator({ storage: new MemStorage(), now: () => 1, windowId: 'w', settle: async () => {} }),
    noteVersion: () => {},
    activate: async () => {},
    now: () => 1_000,
    noteRole,
  })
  pool.syncLogins()
  pool.onSessionChange((k) => sessions.push(k))
})

describe('the pool’s work stays with its session', () => {
  it('guard: a whoami that answers after the sign-out saves no role on the host and no owner verdict', async () => {
    hold.add('/cli/auth/whoami')
    const checking = pool.check(KEY)
    await tick()
    pool.noteSignedOut(KEY)
    const ownerBefore = pool.entry(KEY)?.ownerKeyToken
    release('/cli/auth/whoami', json(200, { username: 'alice', owner: false, role: 'voice_chat', mustChangePassword: false }))
    await checking
    expect(noteRole).not.toHaveBeenCalled()
    expect(pool.entry(KEY)?.ownerKeyToken).toBe(ownerBefore)
    expect(pool.entry(KEY)?.presence ?? null).toBeNull()
  })

  it('guard: a refusal that answers after the sign-out revives nobody and drops no token', async () => {
    hold.add('/cli/auth/whoami')
    const checking = pool.check(KEY)
    await tick()
    pool.noteSignedOut(KEY)
    release('/cli/auth/whoami', json(401, { error: 'expired' }))
    await checking
    await tick()
    expect(logins).toBe(0)
    expect(dropSessionInMemory).not.toHaveBeenCalled()
  })

  it('guard: a revive whose whoami answers after another login writes nothing for it', async () => {
    hold.add('/cli/auth/whoami')
    const reviving = pool.revive(KEY)
    await tick()
    hosts = [host('tok-bob', 'bob')]
    pool.syncLogins()
    release('/cli/auth/whoami', json(200, { username: 'alice', owner: false, role: 'admin', mustChangePassword: false }))
    expect(await reviving).toBe('not-applicable')
    expect(pool.entry(KEY)?.role ?? null).toBeNull()
  })

  it('guard: an automatic sign-in refused after the person signed out drops nothing and writes nothing', async () => {
    hosts = [host('', 'alice')]
    pool.syncLogins()
    const signingIn = pool.revive(KEY)
    await tick()
    await tick()
    expect(logins).toBe(1)
    pool.noteSignedOut(KEY)
    loginGate?.({ ok: false, kind: 'auth', reason: 'no' })
    expect(await signingIn).toBe('not-applicable')
    expect(dropSessionInMemory).not.toHaveBeenCalled()
  })

  it('guard: a revive begun for an older session is never the next login’s answer', async () => {
    hold.add('/cli/auth/whoami')
    const first = pool.revive(KEY)
    await tick()
    hosts = [host('tok-bob', 'bob')]
    pool.syncLogins()
    const second = pool.revive(KEY)
    expect(second).not.toBe(first)
    const firstRole = pool.refreshRole(KEY)
    hosts = [host('tok-carol', 'carol')]
    pool.syncLogins()
    expect(pool.refreshRole(KEY)).not.toBe(firstRole)
  })

  it('guard: a check on its way when the server is forgotten brings nothing back', async () => {
    hold.add('/cli/presence/summary')
    const checking = pool.check(KEY)
    await tick()
    await tick()
    pool.forget(KEY)
    expect(sessions).toEqual([KEY])
    release('/cli/presence/summary', json(200, { workspaces: [], agentActivity: [{ workspaceId: 'rb', status: 'permission', display: 'waiting' }] }))
    await checking
    expect(pool.entry(KEY)?.activity ?? null).toBeNull()
  })

  it('guard: the key now naming another saved server (a re-add) starts a new session', async () => {
    await pool.check(KEY)
    expect(pool.entry(KEY)?.activity).toBeTruthy()
    hosts = [host('tok-alice', 'alice', 'b2')]
    await pool.check(KEY)
    expect(sessions).toContain(KEY)
  })

  it('guard: with the logins taken in at start, the first change of one is seen', async () => {
    // (host-pool-instance calls syncLogins once at start, as this file's setup does.)
    await pool.check(KEY)
    hosts = [host('tok-bob', 'bob')]
    pool.syncLogins()
    expect(sessions).toEqual([KEY])
    expect(pool.entry(KEY)?.activity ?? null).toBeNull()
  })
})
