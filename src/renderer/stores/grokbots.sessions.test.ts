// A server's Grok Bots, as its old login heard them, go with that session:
// another login or a sign-out on the server drops its entry at once, and a
// list still on its way for the old session is dropped when it lands.

import { describe, expect, it, vi } from 'vitest'

const fetched = vi.hoisted(() => ({ resolve: null as null | ((v: unknown) => void) }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/lib/grokbots', async (orig) => ({
  ...(await orig<object>()),
  fetchGrokBots: () => new Promise((r) => (fetched.resolve = r)),
}))

import { useGrokBotsStore } from './grokbots'
import { useConnectHostStore, type ConnectHost } from './connect-host'
import { hostPool } from '@/lib/host-pool-instance'
import { bootSessionEnd } from './session-end'

// As the app does when it loads (boot-app-stores.ts).
bootSessionEnd()

const KEY = 'b.example.k2.dev'
const list = { enabled: true, sendEnabled: true, installed: true, status: { reachable: true, busy: false, activeAgentId: null }, agents: [{ id: 'helper', name: 'Helper', needsYou: true }] }
const host = (token: string): ConnectHost =>
  ({ id: 'b', label: 'Box B', hostname: KEY, port: 443, secure: true, username: 'alice', token, remember: false, lastConnectedAt: null }) as ConnectHost

describe('Grok Bots across logins', () => {
  it('guard: another login on the server drops what its Grok Bots told the old one, at once', () => {
    useConnectHostStore.setState({ hosts: [host('tok-alice')] } as never)
    hostPool.syncLogins()
    useGrokBotsStore.setState({ byHost: { [KEY]: { list, error: null, loading: false } } } as never)
    useConnectHostStore.setState({ hosts: [host('tok-bob')] } as never)
    expect(useGrokBotsStore.getState().byHost[KEY]).toBeUndefined()
  })

  it('guard: a list the old login asked for that lands after the session changed is dropped', async () => {
    const pending = useGrokBotsStore.getState().refresh({ hostKey: KEY } as never)
    useGrokBotsStore.getState().forgetHost(KEY)
    fetched.resolve?.(list)
    await pending
    expect(useGrokBotsStore.getState().byHost[KEY]).toBeUndefined()
    // Asked again for the new login: it counts.
    const again = useGrokBotsStore.getState().refresh({ hostKey: KEY } as never)
    fetched.resolve?.(list)
    await again
    expect(useGrokBotsStore.getState().byHost[KEY]?.list).toEqual(list)
  })
})

describe('Grok Bots: an open chat across logins', () => {
  it('guard: a chat with one of that server’s Grok Bots on screen closes with its session; another server’s stays', () => {
    useGrokBotsStore.setState({ open: { hostKey: KEY, agentId: 'helper' } } as never)
    useGrokBotsStore.getState().forgetHost(KEY)
    expect(useGrokBotsStore.getState().open).toBeNull()
    useGrokBotsStore.setState({ open: { hostKey: 'c.example.k2.dev', agentId: 'helper' } } as never)
    useGrokBotsStore.getState().forgetHost(KEY)
    expect(useGrokBotsStore.getState().open?.hostKey).toBe('c.example.k2.dev')
  })
})
