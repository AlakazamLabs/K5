// Another window's person signs in (Alice's login there replaced by
// Bob's, by hand): in this window too it is a person's sign-in. On this
// window's own server the live line reconnects as Bob (the active host's
// session moves on, as App.tsx's reconnect listens for); another server's
// token is only replaced.

import { describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

import { createHostSessionSync, type HostSessionEvent } from './host-session-sync'
import { onActiveHostChange, useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

const B = 'b.example.k2.dev'
const C = 'c.example.k2.dev'
const host = (id: string, hostname: string, token: string): ConnectHost =>
  ({ id, label: id, hostname, port: 443, secure: true, username: 'alice', token, remember: true, lastConnectedAt: null }) as ConnectHost

function sync(tokens: Record<string, string>, said: HostSessionEvent[] = []) {
  return createHostSessionSync({
    windowId: 'w1',
    emit: async (_name, event) => void said.push(event),
    listen: async () => () => {},
    hosts: () => useConnectHostStore.getState().hosts,
    windowHostKey: () => B,
    resolveToken: async (id) => tokens[id] ?? null,
    setHostToken: (id, token, opts) => useConnectHostStore.getState().setHostToken(id, token, opts),
    dropSessionInMemory: (id) => useConnectHostStore.getState().dropSessionInMemory(id),
    coord: { clearBlock: () => {} },
    pool: { noteSessionRefreshed: () => {}, noteSignedOut: () => {} },
  })
}

describe('another window’s person signs in', () => {
  it('guard: on this window’s own server the live line reconnects as the new person', async () => {
    const b = host('b', B, 'tok-alice')
    useConnectHostStore.setState({ hosts: [b, host('c', C, 'tok-c')], activeHost: b, restrictedHosts: [] } as never)
    const reconnects = vi.fn()
    const off = onActiveHostChange(reconnects)
    await sync({ b: 'tok-bob' }).apply({ hostKey: B, hostId: 'b', kind: 'signed-in', from: 'w2' })
    expect(useConnectHostStore.getState().activeHost).toMatchObject({ token: 'tok-bob' })
    expect(reconnects).toHaveBeenCalledTimes(1)
    off()
  })

  it('on another server only its token is replaced; the live line stays', async () => {
    const b = host('b', B, 'tok-alice')
    useConnectHostStore.setState({ hosts: [b, host('c', C, 'tok-c')], activeHost: b, restrictedHosts: [] } as never)
    const epoch = useConnectHostStore.getState().sessionEpoch
    const reconnects = vi.fn()
    const off = onActiveHostChange(reconnects)
    await sync({ c: 'tok-c-bob' }).apply({ hostKey: C, hostId: 'c', kind: 'signed-in', from: 'w2' })
    expect(useConnectHostStore.getState().hosts[1]!.token).toBe('tok-c-bob')
    expect(useConnectHostStore.getState().sessionEpoch).toBe(epoch)
    expect(reconnects).not.toHaveBeenCalled()
    off()
  })
})
