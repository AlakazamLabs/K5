// Presence S3 — kick-button logic coverage, no DOM harness: the pure
// `canKick` matrix (client-side mirror of the daemon's `handle_kick`
// gate) plus the whoami single-flight cache (one fetch shared across the
// modal's row buttons; host switch invalidates).
//
// Boundary mocks follow presence.test.ts: daemon-cli is mocked BEFORE the
// module import (the component wires `onActiveHostChange` at module
// scope); the connect-host store is REAL so invalidation is proven
// through the actual seam.

import { describe, it, expect, beforeEach, vi } from 'vitest'

// Tauri core — connect-host imports `invoke` at module scope.
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async () => null),
}))

const cli = vi.hoisted(() => ({
  whoami: { role: 'owner', owner: true } as unknown,
  getCalls: [] as string[],
  other: { role: 'member' } as unknown,
}))
vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  const ownServer = primaryOnly(async (route: string) => {
    cli.getCalls.push(route)
    return cli.whoami
  })
  return {
    daemonCliGet: vi.fn(async (scope: { hostKey: string }, route: string) => {
      if (scope.hostKey !== 'other.example') return ownServer(scope as never, route)
      cli.getCalls.push(`other ${route}`)
      return cli.other
    }),
    daemonCliPost: primaryOnly(vi.fn(async () => ({ success: true }))),
  }
})

import {
  canKick,
  fetchViewerRole,
  __resetWhoamiCacheForTests,
} from './PresenceKickButton'
import { daemonCliGet } from '@/lib/daemon-cli'

describe('canKick — the client-side kick matrix (PRD §4)', () => {
  it('owner kicks any non-owner row', () => {
    expect(canKick('owner', 'admin')).toBe(true)
    expect(canKick('owner', 'member')).toBe(true)
  })

  it('nobody kicks the owner row', () => {
    expect(canKick('owner', 'owner')).toBe(false)
    expect(canKick('admin', 'owner')).toBe(false)
    expect(canKick('member', 'owner')).toBe(false)
  })

  it('admin kicks member rows only — never fellow admins', () => {
    expect(canKick('admin', 'member')).toBe(true)
    expect(canKick('admin', 'admin')).toBe(false)
  })

  it('member / unresolved kick nobody', () => {
    expect(canKick('member', 'member')).toBe(false)
    expect(canKick(null, 'member')).toBe(false)
  })
})

describe('fetchViewerRole — whoami single-flight cache', () => {
  beforeEach(() => {
    __resetWhoamiCacheForTests()
    cli.getCalls.length = 0
    cli.whoami = { role: 'owner', owner: true }
    vi.mocked(daemonCliGet).mockClear()
  })

  it('all row buttons opening together share ONE whoami fetch', async () => {
    const [a, b, c] = await Promise.all([
      fetchViewerRole(),
      fetchViewerRole(),
      fetchViewerRole(),
    ])
    expect([a, b, c]).toEqual(['owner', 'owner', 'owner'])
    expect(cli.getCalls).toEqual(['auth/whoami'])
  })

  it('cache invalidation forces a fresh fetch (the host-switch path)', async () => {
    expect(await fetchViewerRole()).toBe('owner')
    cli.whoami = { role: 'member' }
    // Same TTL window → still the cached owner.
    expect(await fetchViewerRole()).toBe('owner')
    __resetWhoamiCacheForTests()
    expect(await fetchViewerRole()).toBe('member')
    expect(cli.getCalls).toEqual(['auth/whoami', 'auth/whoami'])
  })

  it('a pre-roles daemon (no role field) resolves owner:true → owner, else null', async () => {
    cli.whoami = { owner: true }
    expect(await fetchViewerRole()).toBe('owner')
    __resetWhoamiCacheForTests()
    cli.whoami = { owner: false }
    expect(await fetchViewerRole()).toBeNull()
  })

  it('a whoami failure resolves null (button hides; daemon still enforces)', async () => {
    vi.mocked(daemonCliGet).mockRejectedValueOnce(new Error('boom'))
    expect(await fetchViewerRole()).toBeNull()
  })

  // Bite: ask (or cache) for the window's server alone, and an Owner here
  // reads as one on a server where they are a Member.
  it('asks the server it is named, and keeps each server’s answer apart', async () => {
    cli.whoami = { role: 'owner', owner: true }
    const other = { hostKey: 'other.example' } as unknown as import('@/kessel/server-scope').ServerScope
    expect(await Promise.all([fetchViewerRole(), fetchViewerRole(other), fetchViewerRole(other), fetchViewerRole()])).toEqual(['owner', 'member', 'member', 'owner'])
    expect([...cli.getCalls].sort()).toEqual(['auth/whoami', 'other auth/whoami'])
  })

describe('fetchViewerRole: a failed ask is not kept', () => {
  // Bite: read `scope.hostKey` when the ask fails, or drop what stands there.
  it('one that fails late drops only itself: not another server’s answer, nor a newer one', async () => {
    __resetWhoamiCacheForTests()
    const fails: Array<(e: Error) => void> = []
    const late = (): Promise<never> => new Promise((_, no) => fails.push(no))
    const at = { hostKey: 'a.example' }
    const scope = at as unknown as import('@/kessel/server-scope').ServerScope
    vi.mocked(daemonCliGet).mockImplementationOnce(late)
    const first = fetchViewerRole(scope)
    at.hostKey = 'other.example'
    expect(await fetchViewerRole(scope)).toBe('member')
    cli.getCalls.length = 0
    fails[0]!(new Error('503'))
    expect(await first).toBeNull()
    expect(await fetchViewerRole(scope)).toBe('member')
    expect(cli.getCalls).toEqual([])

    __resetWhoamiCacheForTests()
    vi.mocked(daemonCliGet).mockImplementationOnce(late)
    const old = fetchViewerRole(scope)
    __resetWhoamiCacheForTests()
    expect(await fetchViewerRole(scope)).toBe('member')
    cli.getCalls.length = 0
    fails[1]!(new Error('503'))
    expect(await old).toBeNull()
    expect(await fetchViewerRole(scope)).toBe('member')
    expect(cli.getCalls).toEqual([])
  })

  it('asks again after an error, and keeps the answer once there is one', async () => {
    __resetWhoamiCacheForTests()
    cli.getCalls.length = 0
    vi.mocked(daemonCliGet).mockImplementationOnce(async () => {
      throw new Error('503: starting')
    })
    expect(await fetchViewerRole()).toBeNull()
    cli.whoami = { role: 'admin' }
    expect(await fetchViewerRole()).toBe('admin')
    expect(await fetchViewerRole()).toBe('admin')
    expect(vi.mocked(daemonCliGet).mock.calls.filter((c) => c[1] === 'auth/whoami').length).toBeGreaterThanOrEqual(2)
  })
})
})
