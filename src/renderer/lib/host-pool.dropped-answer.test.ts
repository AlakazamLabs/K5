// A dropped line keeps a server's last word (host-pool.ts): when whoami or
// the presence summary gets no answer at all, the last summary (presence,
// who is busy or waiting, cards waiting) stands, and its 24 hours still run
// from when it came (`activityAt`). An answer that says something changes
// it as before.

import { beforeEach, describe, expect, it } from 'vitest'
import { createHostPool, type HostPool } from './host-pool'
import { createLoginCoordinator, type CoordStorage } from './host-login-coord'
import type { ConnectHost } from '@/stores/connect-host'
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
const presence = [{ workspaceId: 'rb', handle: 'bee', name: 'Bee', path: '/w/bee', count: 0, people: [] }]
const host = { id: 'b', label: 'Box B', hostname: KEY, port: 443, secure: true, username: 'alice', token: 'tok-alice', remember: false, lastConnectedAt: null } as ConnectHost

const json = (status: number, body: unknown): Response => new Response(JSON.stringify(body), { status })

let pool: HostPool
let now: number
/** Which request the line drops (no answer at all). */
let drop: 'none' | 'whoami' | 'summary'
let agentActivity: unknown[]

beforeEach(() => {
  now = 1_000_000
  drop = 'none'
  agentActivity = waiting
  pool = createHostPool({
    hosts: () => [host],
    windowHostKey: () => 'local',
    localCreds: async () => {
      throw new Error('no local daemon here')
    },
    http: async (_key, url) => {
      const path = new URL(url).pathname
      if (path === '/cli/auth/whoami') {
        if (drop === 'whoami') throw new TypeError('Load failed')
        return json(200, { username: 'alice', owner: false, role: 'member', mustChangePassword: false })
      }
      if (path === '/cli/presence/summary') {
        if (drop === 'summary') throw new TypeError('Load failed')
        return json(200, { workspaces: presence, agentActivity })
      }
      throw new Error(`unexpected ${url}`)
    },
    bootStatus: async () => ({ version: '0.47.7', protocol: 1, phase: 'ready', instanceId: 'b', features: ['activity-live-busy'] }),
    resolvePassword: async () => null,
    login: async () => ({ ok: false, kind: 'auth', reason: 'no' }),
    dropSessionInMemory: () => {},
    coord: createLoginCoordinator({ storage: new MemStorage(), now: () => now, windowId: 'w', settle: async () => {} }),
    noteVersion: () => {},
    activate: async () => {},
    now: () => now,
  })
})

const entry = () => pool.entry(KEY)

describe('a dropped answer keeps the last word', () => {
  for (const which of ['summary', 'whoami'] as const)
    it(`guard: the ${which} gets no answer: presence, activity and when it came all stand`, async () => {
      await pool.check(KEY)
      expect(entry()?.activity).toEqual(waiting)
      expect(entry()?.activityAt).toBe(1_000_000)
      now += 30_000
      drop = which
      await pool.check(KEY)
      expect(entry()?.presence).toEqual(presence)
      expect(entry()?.activity).toEqual(waiting)
      // Its day still runs from when it came, not from this check.
      expect(entry()?.activityAt).toBe(1_000_000)
      expect(entry()?.auth).toBe('ok')
    })

  it('guard: ten dropped answers in a row on a bad line: the mark stays named, as long as its day lasts', async () => {
    await pool.check(KEY)
    const names = () =>
      homeNeedsYouNames({
        homes: [{ id: 'g1', name: 'Bakery', rows: [{ address: `bee::${KEY}`, workspaceId: 'rb', label: 'Bee' }] }],
        selectedId: 'g1',
        connect: { activeHost: 'local', hosts: [host], connectionStatus: 'connected' },
        projects: [],
        activity: { supported: true, instanceId: null, seq: 0, skewMs: 0, rows: new Map(), workspaces: new Map(), unseenDone: new Map() },
        entries: pool.store.getState().entries,
        rooms: {},
        grok: {},
        unread: { byKey: {} },
        now,
      } as never).join(', ')
    expect(names()).toBe('Bee')
    for (let i = 0; i < 10; i++) {
      now += 30_000
      drop = i % 2 === 0 ? 'summary' : 'whoami'
      await pool.check(KEY)
      expect(names(), `dropped answer ${i + 1}`).toBe('Bee')
    }
  })

  it('guard: an answer that says nobody waits changes it at once', async () => {
    await pool.check(KEY)
    drop = 'summary'
    await pool.check(KEY)
    drop = 'none'
    agentActivity = []
    now += 30_000
    await pool.check(KEY)
    expect(entry()?.activity).toEqual([])
    expect(entry()?.activityAt).toBe(now)
  })
})
