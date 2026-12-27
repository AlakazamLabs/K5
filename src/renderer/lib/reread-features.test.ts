// @vitest-environment jsdom
//
// A server's `/boot-status` read again: what it lists is noted for the server
// it was read from, and only there.

import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-reconnect', () => ({ onDaemonConnected: vi.fn() }))
const boot = vi.hoisted(() => ({ hold: null as Promise<void> | null, body: {} as Record<string, unknown>, noted: [] as unknown[][] }))
vi.mock('@/lib/host-ops', () => ({
  hostBootStatus: vi.fn(async () => {
    if (boot.hold) await boot.hold
    return boot.body
  }),
}))
vi.mock('@/kessel/server-scope', () => ({
  knownServerVersion: (key: string) => (key === 'pinned.example' ? '0.47.6' : null),
  noteServerVersion: (...args: unknown[]) => {
    boot.noted.push(args)
  },
}))

import { rereadServerFeatures } from './reread-features'
import { hostBootStatus } from '@/lib/host-ops'
import { useConnectHostStore } from '@/stores/connect-host'
import type { ServerScope } from '@/kessel/server-scope'

afterEach(() => {
  Object.assign(boot, { hold: null, body: {}, noted: [] })
  useConnectHostStore.setState({ activeHost: 'local', serverVersion: null } as never)
})

describe('reading a server’s features again', () => {
  // Bite: read `scope.hostKey` after the read, and B gets A's features.
  it('the window moving meanwhile notes nothing for either server', async () => {
    let host = 'a.example'
    const windowScope = {
      id: 'primary',
      isPrimary: true,
      get hostKey() { return host },
      get connectionKey() { return host },
      isRemote: true,
      isWindowHost: () => true,
      creds: async () => ({ token: 't' }),
      httpBase: async () => `https://${host}`,
    } as unknown as ServerScope
    let go: () => void = () => undefined
    boot.hold = new Promise<void>((done) => (go = done))
    boot.body = { ready: true, version: '0.47.7', features: ['admin-agents-v1'] }
    const read = rereadServerFeatures(windowScope)
    await new Promise((r) => setTimeout(r, 0))
    host = 'b.example'
    go()
    await read
    expect(boot.noted).toEqual([])
    // Not moved: noted for its own server.
    boot.hold = null
    await rereadServerFeatures(windowScope)
    expect(boot.noted).toEqual([['b.example', '0.47.7', ['admin-agents-v1']]])
  })

  // Bite: compare the server alone, or only once the answer is there.
  it('there and back again meanwhile: nothing is sent, nothing is noted', async () => {
    let host = 'a.example'
    const asked = vi.mocked(hostBootStatus).mock.calls.length
    const go = (to: string): void => {
      host = to
      useConnectHostStore.setState((s) => ({ sessionEpoch: s.sessionEpoch + 1 }))
    }
    const windowScope = {
      id: 'primary',
      isPrimary: true,
      get hostKey() { return host },
      get connectionKey() { return host },
      isRemote: true,
      isWindowHost: () => true,
      creds: async () => {
        go('b.example')
        return { token: 't-a' }
      },
      httpBase: async () => {
        const base = `https://${host}`
        go('a.example')
        return base
      },
    } as unknown as ServerScope
    boot.body = { ready: true, version: '0.47.7', features: ['admin-agents-v1'] }
    await rereadServerFeatures(windowScope)
    expect(vi.mocked(hostBootStatus).mock.calls.length).toBe(asked)
    expect(boot.noted).toEqual([])
  })

  // Bite: fall back to the window's version for any server.
  it('a pinned server without a version keeps its own, never the window’s', async () => {
    useConnectHostStore.setState({ serverVersion: '9.9.9' } as never)
    const pinned = {
      id: 'host:pinned.example',
      isPrimary: false,
      hostKey: 'pinned.example',
      connectionKey: 'host:pinned.example',
      isRemote: true,
      isWindowHost: () => false,
      creds: async () => ({ token: 't' }),
      httpBase: async () => 'https://pinned.example',
    } as unknown as ServerScope
    boot.body = { ready: true, features: ['admin-agents-v1'] }
    await rereadServerFeatures(pinned)
    expect(boot.noted).toEqual([['pinned.example', '0.47.6', ['admin-agents-v1']]])
    const windowScope = { ...pinned, id: 'primary', isPrimary: true, hostKey: 'w.example', connectionKey: 'w.example', isWindowHost: () => true } as unknown as ServerScope
    boot.noted = []
    await rereadServerFeatures(windowScope)
    expect(boot.noted).toEqual([['w.example', '9.9.9', ['admin-agents-v1']]])
  })
})
