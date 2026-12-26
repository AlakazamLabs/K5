// @vitest-environment jsdom
// The window moves to another server while the last one's answer is still on
// its way, through the real gate. The store moves at once; React runs the
// gate's cleanup after it. In between, an answer from A must not be filed under
// B: not its version, features, serverId, names or air-gap. React does
// that work in a microtask it queues; the tests hold it back, which is that gap.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => {
  globalThis.fetch = (async () => new Response('{}', { status: 200 })) as typeof fetch
  const real = globalThis.queueMicrotask.bind(globalThis)
  const gap = { held: false, work: [] as Array<() => void> }
  // React takes this function when it loads.
  globalThis.queueMicrotask = (fn) => {
    if (gap.held && /react-dom/.test(new Error().stack ?? '')) gap.work.push(fn)
    else real(fn)
  }
  return {
    gap,
    /** Requests waiting for their answer, by `<host> <path>`. */
    held: new Map<string, (r: Response) => void>(),
    hold: new Set<string>(),
    asked: [] as string[],
    versions: [] as Array<(v: string) => void>,
    holdVersion: false,
  }
})

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async (cmd: string) => (cmd === 'daemon_ws_url' ? { state: 'available', port: 4100, token: 'own' } : null)) }))
vi.mock('@tauri-apps/api/app', () => ({
  getVersion: () => (h.holdVersion ? new Promise<string>((r) => h.versions.push(r)) : Promise.resolve('0.47.7')),
}))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/components/TopBar/GateChrome', () => ({ default: () => null }))
vi.mock('@/App', () => ({ default: () => null, HomeRoomsHost: () => null, ZenHost: () => null, CallRingHost: () => null }))

import { act, cleanup, render, waitFor } from '@testing-library/react'
import { ConnectionGate } from './ConnectionGate'
import { useConnectHostStore, type ActiveHost, type ConnectHost } from '@/stores/connect-host'
import { knownServerVersion, noteServerVersion, reportedSupports } from '@/kessel/server-scope'
import { fromWireAddress, noteServerId, onServerIdsChanged, resetServerIdsForTests, serverIdForHost, toWireAddress } from '@/lib/server-ids'
import { createHomesStore, type KeyValueStorage } from '@/stores/homes'
import type { AddedProject } from '@/stores/home-projects'
import { FakeHomeServer } from '@/lib/homes-sync/fake-server'
import { HomesSyncRunner } from '@/lib/homes-sync/runner'
import { resetServerCliForTests, serverCliName } from '@/lib/server-cli'
import { isAirgap, setConnectedAirgap } from '@/lib/airgap'

const host = (name: string): ConnectHost =>
  ({ id: `id-${name}`, label: name, hostname: `${name}.k2.dev`, port: 443, secure: true, token: `tok-${name}`, remember: false, lastConnectedAt: null }) as ConnectHost
const LOCAL_ID = 'cccccccccccccccc'
const A = host('alice')
const B = host('bob')

const body = (serverId: string, version: string, cliName: string, airgap: boolean): string =>
  JSON.stringify({ view: 'full', version, protocol: 1, protocolMin: 1, phase: 'ready', detail: '', instanceId: serverId, serverId, features: ['daemon-activity'], cliName, airgap: { enabled: airgap } })
const OF_A = body('aaaaaaaaaaaaaaaa', '0.47.1', 'cli-a', true)
const OF_B = body('bbbbbbbbbbbbbbbb', '0.47.7', 'cli-b', false)

/** Everything a `/boot-status` answer leaves behind for `hostKey`. */
const known = (hostKey: string): unknown[] => [
  knownServerVersion(hostKey), reportedSupports(hostKey, 'daemon-activity'), serverIdForHost(hostKey), serverCliName({ hostKey }).startsWith('cli-'),
]
const NOTHING = [null, false, null, false]
const flush = async (): Promise<void> => {
  for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 0))
}

beforeEach(() => {
  h.held.clear()
  h.hold.clear()
  h.asked.length = 0
  h.holdVersion = false
  h.versions.length = 0
  localStorage.clear()
  sessionStorage.clear()
  resetServerIdsForTests()
  resetServerCliForTests()
  for (const k of ['local', 'alice.k2.dev', 'bob.k2.dev']) noteServerVersion(k, null, [])
  setConnectedAirgap(false)
  Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => 'visible' })
  vi.stubGlobal('fetch', async (input: RequestInfo | URL) => {
    const u = new URL(String(input))
    const key = `${u.hostname} ${u.pathname}`
    h.asked.push(key)
    if (h.hold.has(key)) return new Promise<Response>((r) => h.held.set(key, r))
    if (u.pathname === '/boot-status') return new Response(u.hostname === 'alice.k2.dev' ? OF_A : OF_B, { status: 200 })
    return new Response('{}', { status: 200 })
  })
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  setConnectedAirgap(false)
  useConnectHostStore.setState({ activeHost: 'local', hosts: [], recovery: { kind: 'connected' } } as never)
})

function open(on: ActiveHost): void {
  useConnectHostStore.setState({ hosts: [A, B], activeHost: on, recovery: { kind: 'connected' }, hydrateFromDisk: async () => undefined } as never)
  render(<ConnectionGate />)
}

/** Run `fn` with React's own work held back: the store has moved, the gate's
 *  cleanup hasn't run. */
async function inTheGap(fn: () => Promise<void>): Promise<void> {
  h.gap.held = true
  try {
    await fn()
    expect(h.gap.work.length, 'React had work to do').toBeGreaterThan(0)
  } finally {
    h.gap.held = false
    const work = h.gap.work.splice(0)
    await act(async () => {
      for (const w of work) w()
      await flush()
    })
  }
}

/** Move the window to B, let A's answer in, and look before React's cleanup. */
async function switchWhile(answer: () => void): Promise<void> {
  // Nothing of B's own may answer inside the gap.
  h.hold.add('bob.k2.dev /boot-status')
  await inTheGap(async () => {
    useConnectHostStore.getState().selectHost(B)
    answer()
    await flush()
    expect(known('bob.k2.dev')).toEqual(NOTHING)
    expect(isAirgap()).toBe(false)
    expect(useConnectHostStore.getState().serverVersion).toBeNull()
  })
}

/** Then B's own answer is taken as usual. */
async function thenBAnswers(): Promise<void> {
  await waitFor(() => expect(h.held.has('bob.k2.dev /boot-status')).toBe(true))
  h.hold.clear()
  await act(async () => {
    h.held.get('bob.k2.dev /boot-status')!(new Response(OF_B, { status: 200 }))
    await flush()
  })
  await waitFor(() => expect(known('bob.k2.dev')).toEqual(['0.47.7', true, 'bbbbbbbbbbbbbbbb', true]))
  expect(serverCliName({ hostKey: 'bob.k2.dev' })).toBe('cli-b')
  // A's id never stood under B, so nothing says B used to answer with it.
  expect(localStorage.getItem('k2.serverIds.v1') ?? '').not.toContain('aaaaaaaaaaaaaaaa":"bob')
}

describe('a switch while the last server\'s answer is on its way', () => {
  it('its /boot-status arrives after the switch', async () => {
    h.hold.add('alice.k2.dev /boot-status')
    open(A)
    await waitFor(() => expect(h.held.has('alice.k2.dev /boot-status')).toBe(true))
    await switchWhile(() => h.held.get('alice.k2.dev /boot-status')!(new Response(OF_A, { status: 200 })))
    await thenBAnswers()
  })

  it('its /boot-status was in, and the login check answers after the switch', async () => {
    h.hold.add('alice.k2.dev /cli/auth/whoami')
    open(A)
    await waitFor(() => expect(h.held.has('alice.k2.dev /cli/auth/whoami')).toBe(true))
    // A's own flag, set while the window was on A, goes with the switch's own answer.
    setConnectedAirgap(false)
    await switchWhile(() => h.held.get('alice.k2.dev /cli/auth/whoami')!(new Response(JSON.stringify({ username: 'ana', owner: false, role: 'member' }), { status: 200 })))
    await thenBAnswers()
  })

  it('an answer that comes long after the switch never sets the air-gap flag, on a server or on this computer', async () => {
    for (const next of [B, 'local'] as const) {
      h.hold.clear()
      h.hold.add('alice.k2.dev /boot-status')
      open(A)
      await waitFor(() => expect(h.held.has('alice.k2.dev /boot-status')).toBe(true))
      // The switch is over and the next server's own answer is in: not air-gapped.
      await act(async () => {
        useConnectHostStore.getState().selectHost(next)
        await flush()
      })
      const key = next === 'local' ? 'local' : 'bob.k2.dev'
      await waitFor(() => expect(knownServerVersion(key)).toBe('0.47.7'))
      expect(isAirgap()).toBe(false)
      await act(async () => {
        h.held.get('alice.k2.dev /boot-status')!(new Response(OF_A, { status: 200 }))
        await flush()
      })
      expect(isAirgap(), key).toBe(false)
      expect(serverIdForHost(key), key).toBe('bbbbbbbbbbbbbbbb')
      cleanup()
      h.held.clear()
      noteServerVersion(key, null, [])
    }
  })

  it('B\'s stored id, Home rows and added projects stay as they are, here and on the home server', async () => {
    noteServerId('local', LOCAL_ID)
    noteServerId('alice.k2.dev', 'aaaaaaaaaaaaaaaa')
    noteServerId('bob.k2.dev', 'bbbbbbbbbbbbbbbb')
    const mem = (): KeyValueStorage => {
      const m = new Map<string, string>()
      return { getItem: (k) => m.get(k) ?? null, setItem: (k, v) => void m.set(k, v) }
    }
    const kv = mem()
    const store = createHomesStore({ local: kv, session: mem(), newId: () => 'h-1' })
    const home = store.getState().homes[0].id
    store.getState().addRow(home, { address: 'atlas::bob.k2.dev', workspaceId: 'w-b', label: 'Atlas' })
    store.getState().addRow(home, { address: 'nova::alice.k2.dev', workspaceId: 'w-a', label: 'Nova' })
    let projects: AddedProject[] = [{ address: 'g-1::bob.k2.dev', label: 'Site' }]
    const server = new FakeHomeServer(LOCAL_ID)
    server.kinds = ['home', 'row', 'person', 'channel', 'project']
    const runner = new HomesSyncRunner({
      store,
      projects: { get: () => projects, ok: () => true, applySynced: (l) => { projects = [...l]; return true }, flush: () => true, subscribe: () => () => undefined },
      transport: server.transport(),
      kv,
      addresses: { toWire: toWireAddress, fromWire: (a) => fromWireAddress(a) },
      noteServerId: (id) => noteServerId('local', id),
      now: () => Date.now(),
      newDeviceId: () => 'dev-1',
      device: { name: 'mac', platform: 'macos' },
      onStatus: () => undefined,
      debounceMs: 0,
    })
    const off = onServerIdsChanged(() => runner.poke())
    runner.start()
    await runner.syncNow()
    const seen = (): unknown => ({
      id: serverIdForHost('bob.k2.dev'),
      rows: store.getState().homes[0].rows.map((r) => r.address),
      projects: projects.map((p) => p.address),
      onServer: [...server.items.values()].map((s) => `${'address' in s.item ? s.item.address : s.item.kind}${s.item.deleted ? ' deleted' : ''}`).sort(),
    })
    const before = seen()
    expect(before).toEqual({
      id: 'bbbbbbbbbbbbbbbb',
      rows: ['atlas::bob.k2.dev', 'nova::alice.k2.dev'],
      projects: ['g-1::bob.k2.dev'],
      onServer: ['atlas::bbbbbbbbbbbbbbbb', 'g-1::bbbbbbbbbbbbbbbb', 'home', 'nova::aaaaaaaaaaaaaaaa'],
    })
    h.hold.add('alice.k2.dev /boot-status')
    h.hold.add('bob.k2.dev /boot-status')
    open(A)
    await waitFor(() => expect(h.held.has('alice.k2.dev /boot-status')).toBe(true))
    await inTheGap(async () => {
      useConnectHostStore.getState().selectHost(B)
      h.held.get('alice.k2.dev /boot-status')!(new Response(OF_A, { status: 200 }))
      await flush()
      await runner.syncNow()
    })
    await runner.syncNow()
    expect(seen()).toEqual(before)
    await thenBAnswers()
    await runner.syncNow()
    expect(seen()).toEqual(before)
    off()
    runner.stop()
  })

  it('from this computer, before it was asked at all: B is not asked by the old round', async () => {
    h.holdVersion = true
    open('local')
    await waitFor(() => expect(h.versions.length).toBeGreaterThan(0))
    h.hold.add('bob.k2.dev /boot-status')
    await inTheGap(async () => {
      useConnectHostStore.getState().selectHost(B)
      for (const v of h.versions.splice(0)) v('0.47.7')
      await flush()
      expect(h.asked.filter((k) => k.endsWith('/boot-status'))).toEqual([])
    })
    await thenBAnswers()
  })
})
