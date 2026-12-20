// @vitest-environment jsdom
// The window moves to another server (the real switch: the connect-host
// store's active host): the last server's sound choices are gone at once,
// also on a server from before 0.47.7, which never sends its own.

import { afterEach, beforeEach, expect, it, vi } from 'vitest'

const net = vi.hoisted(() => ({ get: vi.fn<(scope: { hostKey: string }, route: string) => Promise<unknown>>() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: (scope: { hostKey: string }, route: string) => (route === 'notify/prefs' ? net.get(scope, route) : Promise.reject(new Error(`no ${route} here`))),
}))

import { __resetServerScopesForTests, noteServerVersion, primaryScope, scopeForHost } from '@/kessel/server-scope'
import { homeHostKey } from '@/lib/host-key'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import '@/stores/active-agents'
import { __resetMySoundsForTests, agentSoundOn, attachMySounds, mySounds } from './my-sounds'

const host = (id: string): ConnectHost =>
  ({ id: `h-${id}`, label: id, hostname: `${id}.example.com`, port: 443, secure: true, token: 'sess', username: 'sam', remember: false, lastConnectedAt: null }) as ConnectHost
const answer = (sound: boolean): unknown => ({
  principal: 'sam',
  sound: { all: null, when: null, tone: null, volume: null, default: { on: true, tone: 'chime', volume: 50 } },
  workspaces: [{ projectId: 'p1', name: 'p1', threadPush: true, sound, soundSource: 'user' }],
})
const settle = (): Promise<void> => new Promise((r) => setTimeout(r, 0))

beforeEach(async () => {
  __resetMySoundsForTests()
  __resetServerScopesForTests()
  net.get.mockReset()
  noteServerVersion(homeHostKey(host('a')), '0.47.7', ['notify-sound-v1'])
  noteServerVersion(homeHostKey(host('b')), '0.47.7', ['notify-sound-v1'])
  noteServerVersion(homeHostKey(host('old')), '0.47.6', [])
  useConnectHostStore.setState({ hosts: [host('a'), host('b'), host('old')], activeHost: host('a') })
  net.get.mockResolvedValueOnce(answer(true))
  attachMySounds(primaryScope())
  await settle()
  expect(agentSoundOn(mySounds('primary'), 'p1')).toBe(true)
})
afterEach(() => {
  __resetMySoundsForTests()
  useConnectHostStore.setState({ hosts: [], activeHost: 'local', restrictedHosts: [] })
})

it('to a server from before 0.47.7: none of the last server’s choices are left', async () => {
  useConnectHostStore.setState({ activeHost: host('old') })
  await settle()
  expect(mySounds('primary')).toBeNull()
  expect(net.get).toHaveBeenCalledTimes(1)
})

it('to another 0.47.7 server: gone at once, then that server’s own', async () => {
  net.get.mockResolvedValueOnce(answer(false))
  useConnectHostStore.setState({ activeHost: host('b') })
  expect(mySounds('primary')).toBeNull()
  await settle()
  expect(agentSoundOn(mySounds('primary'), 'p1')).toBe(false)
})

it('re-signing in on a pinned remote room’s server without switching resets its choices at once', async () => {
  const remote = scopeForHost(homeHostKey(host('b')))
  net.get.mockResolvedValueOnce(answer(true))
  attachMySounds(remote)
  await settle()
  expect(agentSoundOn(mySounds(remote.id), 'p1')).toBe(true)

  // Re-sign-in for management (signInActivate: false): activeHost stays on a.
  net.get.mockResolvedValueOnce(answer(false))
  useConnectHostStore.getState().setHostToken('h-b', 'sess-user-2', { signIn: true })
  expect(mySounds(remote.id)).toBeNull()
  expect(agentSoundOn(mySounds('primary'), 'p1')).toBe(true)
  await settle()
  expect(agentSoundOn(mySounds(remote.id), 'p1')).toBe(false)
})

it('signing out or holding a restricted session on a pinned remote room clears cached choices without refetching', async () => {
  const remote = scopeForHost(homeHostKey(host('b')))
  net.get.mockResolvedValueOnce(answer(true))
  attachMySounds(remote)
  await settle()
  expect(agentSoundOn(mySounds(remote.id), 'p1')).toBe(true)
  const callsBefore = net.get.mock.calls.length

  useConnectHostStore.getState().setHostToken('h-b', 'temp-tok', { restricted: true, signIn: true })
  expect(mySounds(remote.id)).toBeNull()
  await settle()
  expect(net.get).toHaveBeenCalledTimes(callsBefore)

  // Completing rotation with a full token reads the new login's choices.
  net.get.mockResolvedValueOnce(answer(false))
  useConnectHostStore.getState().setHostToken('h-b', 'full-tok', { restricted: false, signIn: true })
  await settle()
  expect(agentSoundOn(mySounds(remote.id), 'p1')).toBe(false)

  // Signing out clears again without firing a read.
  const callsAfter = net.get.mock.calls.length
  useConnectHostStore.getState().dropSessionInMemory('h-b')
  expect(mySounds(remote.id)).toBeNull()
  await settle()
  expect(net.get).toHaveBeenCalledTimes(callsAfter)
})
