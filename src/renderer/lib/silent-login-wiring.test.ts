// The app's own wiring of a silent sign-in (lib/host-pool-instance.ts,
// stores/connect-host.ts, lib/auto-sign-in.ts): a token stored by an
// automatic sign-in with the saved name and password keeps what the pool
// knew; a token stored by a person's own sign-in clears it before anything
// is drawn.

import { describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

import { hostPool } from './host-pool-instance'
import { asSilentLogin } from './connect-host-hooks'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

const KEY = 'b.example.k2.dev'
const host = (token: string): ConnectHost =>
  ({ id: 'b', label: 'Box B', hostname: KEY, port: 443, secure: true, username: 'alice', token, remember: false, lastConnectedAt: null }) as ConnectHost
const waiting = [{ workspaceId: 'rb', status: 'permission', display: 'waiting' }]

function knownFacts(): void {
  hostPool.store.setState((s) => ({
    entries: {
      ...s.entries,
      [KEY]: { hostKey: KEY, saved: true, hostId: 'b', reach: 'offline', boot: null, auth: 'ok', authNote: null, role: 'member', presence: [], activity: waiting, activityAt: 1, offlineStreak: 1, checkedAt: 1 } as never,
    },
  }))
}

describe('a silent sign-in, wired through the app', () => {
  it('guard: the saved login signing in again by itself keeps the server’s last word; a person’s own sign-in clears it', async () => {
    useConnectHostStore.setState({ hosts: [host('tok-1')] } as never)
    hostPool.syncLogins()
    knownFacts()
    await asSilentLogin(KEY, async () => useConnectHostStore.getState().setHostToken('b', 'tok-2', { silent: true }))
    expect(hostPool.entry(KEY)?.activity).toEqual(waiting)
    useConnectHostStore.getState().setHostToken('b', 'tok-3', { signIn: true })
    expect(hostPool.entry(KEY)?.activity ?? null).toBeNull()
  })

  it('guard: a token marked silent outside a silent sign-in (nobody began one) is a new session', () => {
    useConnectHostStore.setState({ hosts: [host('tok-4')] } as never)
    hostPool.syncLogins()
    knownFacts()
    useConnectHostStore.getState().setHostToken('b', 'tok-5', { silent: true })
    expect(hostPool.entry(KEY)?.activity ?? null).toBeNull()
  })
})
