// This computer's own daemon, read through its pinned scope while the window
// is on another server (Home's Keep awake): a refused connection forgets the
// local creds before the one retry, so a daemon that stopped or moved to a
// new port is read again from its port file.

import { beforeEach, describe, expect, it, vi } from 'vitest'

const mem = new Map<string, string>()
vi.stubGlobal('localStorage', {
  getItem: (k: string) => (mem.has(k) ? mem.get(k)! : null),
  setItem: (k: string, v: string) => void mem.set(k, v),
  removeItem: (k: string) => void mem.delete(k),
  clear: () => mem.clear(),
})

const h = vi.hoisted(() => ({
  getLocalDaemonWs: vi.fn(),
  invalidateDaemonWs: vi.fn(),
  resolveWindowHostCreds: vi.fn(),
}))

vi.mock('@/kessel/daemon-ws', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/kessel/daemon-ws')>()
  return {
    ...actual,
    getLocalDaemonWs: (...a: unknown[]) => h.getLocalDaemonWs(...a),
    invalidateDaemonWs: (...a: unknown[]) => h.invalidateDaemonWs(...a),
    resolveWindowHostCreds: (...a: unknown[]) => h.resolveWindowHostCreds(...a),
  }
})

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))

import { daemonCliGet } from './daemon-cli'
import { scopeForHost } from '@/kessel/server-scope'
import { LOCAL_HOME_HOST } from '@/lib/host-key'
import { __resetConnectHostStoreForTests, useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

const OTHER_SERVER: ConnectHost = {
  id: 'h1',
  label: 'Build box',
  hostname: 'build.example.k2.dev',
  username: 'alice',
  port: 443,
  secure: true,
  token: 'remote-token',
  remember: false,
  lastConnectedAt: null,
}

function okRes(body: unknown): Response {
  return { ok: true, status: 200, url: '', text: async () => JSON.stringify(body) } as unknown as Response
}

describe('this computer’s daemon while the window is on another server', () => {
  beforeEach(() => {
    mem.clear()
    __resetConnectHostStoreForTests()
    useConnectHostStore.getState().addHost(OTHER_SERVER)
    useConnectHostStore.getState().selectHost(OTHER_SERVER)
    h.getLocalDaemonWs.mockReset()
    h.invalidateDaemonWs.mockReset()
    h.resolveWindowHostCreds.mockReset()
  })

  it('guard: a refused connection forgets the local creds and reads them again before the retry', async () => {
    h.getLocalDaemonWs
      .mockResolvedValueOnce({ port: 47001, token: 'old', host: '127.0.0.1', secure: false })
      .mockResolvedValueOnce({ port: 47002, token: 'new', host: '127.0.0.1', secure: false })
    const fetchMock = vi
      .fn()
      .mockRejectedValueOnce(new TypeError('Failed to fetch'))
      .mockResolvedValueOnce(okRes({ keepAwake: { mode: 'off' } }))
    vi.stubGlobal('fetch', fetchMock)

    const scope = scopeForHost(LOCAL_HOME_HOST)
    expect(scope.isRemote).toBe(false)
    expect(scope.isWindowHost()).toBe(false)
    await expect(daemonCliGet(scope, 'power/status')).resolves.toEqual({ keepAwake: { mode: 'off' } })

    expect(h.invalidateDaemonWs).toHaveBeenCalledTimes(1)
    expect(h.getLocalDaemonWs).toHaveBeenCalledTimes(2)
    expect(String(fetchMock.mock.calls[1][0])).toContain('127.0.0.1:47002/cli/power/status')
    // Never the window's server.
    expect(h.resolveWindowHostCreds).not.toHaveBeenCalled()
  })

  it('guard: a daemon that stays down rejects, so Keep awake says it is not running', async () => {
    h.getLocalDaemonWs.mockResolvedValue({ port: 47001, token: 'old', host: '127.0.0.1', secure: false })
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new TypeError('Failed to fetch')))
    await expect(daemonCliGet(scopeForHost(LOCAL_HOME_HOST), 'power/status')).rejects.toThrow('Failed to fetch')
    expect(h.invalidateDaemonWs).toHaveBeenCalled()
  })
})
