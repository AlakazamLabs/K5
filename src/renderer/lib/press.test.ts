// The press: what changed since the click, in a fixed order, from the real
// connect-host store's own actions (never hand-set state), and no token in it.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => undefined) }))

import { useConnectHostStore, __resetConnectHostStoreForTests, type ConnectHost } from '@/stores/connect-host'
import { primaryScope, scopeForHost, type ServerScope } from '@/kessel/server-scope'
import { homeHostKey } from '@/lib/host-key'
import { createRoomDisposal } from '@/stores/tabs-room-disposed'
import { takePress, loginOn, signInMark, __resetPressForTests, type GoneReason, type PressRoom } from './press'

function host(over: Partial<ConnectHost> = {}): ConnectHost {
  return { id: 'a', label: 'Box A', hostname: '10.20.0.5', port: 47800, username: 'alice', token: 'tok-alice-1', secure: false, remember: false, lastConnectedAt: null, ...over }
}
const OTHER = host({ id: 'b', label: 'Box B', hostname: '10.20.0.6', username: 'alice', token: 'tok-b-1' })

function fakeRoom(scope: ServerScope, workspace = 'p1:w1') {
  let id: string | null = workspace
  const listeners = new Set<() => void>()
  const disposal = createRoomDisposal()
  const room: PressRoom = {
    scope,
    roomId: () => id,
    tabs: {
      subscribe: ((fn: () => void) => {
        listeners.add(fn)
        return () => void listeners.delete(fn)
      }) as PressRoom['tabs']['subscribe'],
      room: disposal,
    },
  }
  return {
    room,
    moveTo(next: string) {
      id = next
      for (const fn of [...listeners]) fn()
    },
    close: () => disposal.begin(),
    listeners,
  }
}

const store = () => useConnectHostStore.getState()

/** The window on server A, signed in as alice. */
function onA(over: Partial<ConnectHost> = {}): ConnectHost {
  const a = host(over)
  expect(store().addHost(a)).toBe(true)
  store().selectHost(a)
  return a
}

function watch(press: ReturnType<typeof takePress>) {
  const told: GoneReason[] = []
  const stop = press.onGone((r) => told.push(r))
  return { told, stop }
}

beforeEach(() => {
  __resetConnectHostStoreForTests()
  __resetPressForTests()
})
afterEach(() => vi.restoreAllMocks())

describe('the press: each change alone', () => {
  it('guard: nothing changed: gone() is null and nobody is told', () => {
    onA()
    const r = fakeRoom(primaryScope())
    const press = takePress(r.room, { cwd: '/w', group: 0 })
    const w = watch(press)
    store().setConnectionStatus('connected')
    expect(press.gone()).toBeNull()
    expect(w.told).toEqual([])
    expect([press.cwd, press.group]).toEqual(['/w', 0])
  })

  it('guard: the room closed', () => {
    onA()
    const r = fakeRoom(primaryScope())
    const press = takePress(r.room, { cwd: '/w', group: 0 })
    const w = watch(press)
    r.close()
    expect(press.gone()).toBe('closed')
    expect(w.told).toEqual(['closed'])
  })

  it('guard: the window went to another server', () => {
    onA()
    store().addHost(OTHER)
    const r = fakeRoom(primaryScope())
    const press = takePress(r.room, { cwd: '/w', group: 0 })
    const w = watch(press)
    store().selectHost(store().hosts.find((h) => h.id === 'b')!)
    expect(press.gone()).toBe('server')
    expect(w.told).toEqual(['server'])
  })

  it('guard: another server and back still counts as another server', () => {
    const a = onA()
    store().addHost(OTHER)
    const r = fakeRoom(primaryScope())
    const press = takePress(r.room, { cwd: '/w', group: 0 })
    store().selectHost(store().hosts.find((h) => h.id === 'b')!)
    store().selectHost(store().hosts.find((h) => h.id === a.id)!)
    expect(press.gone()).toBe('server')
  })

  it('guard: the window went to another workspace', () => {
    onA()
    const r = fakeRoom(primaryScope())
    const press = takePress(r.room, { cwd: '/w', group: 0 })
    const w = watch(press)
    r.moveTo('p1:w2')
    expect(press.gone()).toBe('workspace')
    expect(w.told).toEqual(['workspace'])
  })

  it('guard: the same person signing in again on the window’s server counts as another sign-in', () => {
    const a = onA()
    const r = fakeRoom(primaryScope())
    const press = takePress(r.room, { cwd: '/w', group: 0 })
    const w = watch(press)
    const epoch = store().sessionEpoch
    store().setHostToken(a.id, 'tok-alice-2', { signIn: true })
    expect(store().sessionEpoch).toBe(epoch + 1)
    expect(press.gone()).toBe('login')
    expect(w.told).toEqual(['login'])
  })
})

describe('the press: sign-in changes', () => {
  it('guard: the window’s server: signed out, then someone else signs in', () => {
    const a = onA()
    const r = fakeRoom(primaryScope())
    const press = takePress(r.room, { cwd: '/w', group: 0 })
    const w = watch(press)
    const before = loginOn(primaryScope())
    store().expireSession(a.id)
    expect(w.told).toEqual(['login'])
    expect(store().addHost({ ...store().hosts.find((h) => h.id === a.id)!, username: 'bob', token: 'tok-bob-1' })).toBe(true)
    store().setHostToken(a.id, 'tok-bob-1')
    // Who is signed in says so by itself, whatever the session count does.
    expect(before).toContain('name alice')
    expect(loginOn(primaryScope())).toContain('name bob')
    expect(primaryScope().connectionKey).toBe(`a:10.20.0.5:47800`)
    expect(press.gone()).toBe('login')
  })

  it('guard: another server’s room: signed out, then someone else signs in', () => {
    store().addHost(OTHER)
    const scope = scopeForHost(homeHostKey(OTHER))
    const r = fakeRoom(scope)
    const press = takePress(r.room, { cwd: '/w', group: 0 })
    const w = watch(press)
    store().clearHostToken('b')
    expect(w.told).toEqual(['login'])
    store().addHost({ ...store().hosts.find((h) => h.id === 'b')!, username: 'bob' })
    store().setHostToken('b', 'tok-bob-b', { silent: true })
    expect(loginOn(scope)).toContain('name bob')
    expect(press.gone()).toBe('login')
  })

  it('guard: signed out in between counts, also when the same person is back by now', () => {
    const a = onA()
    const r = fakeRoom(primaryScope())
    const press = takePress(r.room, { cwd: '/w', group: 0 })
    const before = loginOn(primaryScope())
    store().expireSession(a.id)
    store().setHostToken(a.id, 'tok-alice-3', { silent: true })
    expect(loginOn(primaryScope())).toBe(before)
    expect(press.gone()).toBe('login')
  })

  it('guard: another server’s room: signed out and back as the same person, automatically, counts', () => {
    store().addHost(OTHER)
    const scope = scopeForHost(homeHostKey(OTHER))
    const press = takePress(fakeRoom(scope).room, { cwd: '/w', group: 0 })
    const before = loginOn(scope)
    store().clearHostToken('b')
    store().setHostToken('b', 'tok-b-2', { silent: true })
    expect(loginOn(scope)).toBe(before)
    expect(press.gone()).toBe('login')
  })

  it('guard: nobody signed in at the press: signing in and out again counts', () => {
    const a = onA({ token: '' })
    const r = fakeRoom(primaryScope())
    const press = takePress(r.room, { cwd: '/w', group: 0 })
    const w = watch(press)
    expect(loginOn(primaryScope())).toBeNull()
    store().setHostToken(a.id, 'tok-alice-4', { signIn: true })
    store().expireSession(a.id)
    expect(loginOn(primaryScope())).toBeNull()
    expect(press.gone()).toBe('login')
    expect(w.told).toEqual(['login'])
  })

  it('guard: another server’s room: the same person signing in again (not the automatic one) counts; the automatic one alone doesn’t', () => {
    store().addHost(OTHER)
    const scope = scopeForHost(homeHostKey(OTHER))
    const quiet = takePress(fakeRoom(scope).room, { cwd: '/w', group: 0 })
    store().setHostToken('b', 'tok-b-3', { silent: true })
    expect(quiet.gone()).toBeNull()
    const press = takePress(fakeRoom(scope).room, { cwd: '/w', group: 0 })
    const w = watch(press)
    store().setHostToken('b', 'tok-b-4')
    expect(press.gone()).toBe('login')
    expect(w.told).toEqual(['login'])
  })

  it('an older login saved without a name: a refreshed token reads as another sign-in (the safe side)', () => {
    const a = onA({ username: undefined })
    const press = takePress(fakeRoom(primaryScope()).room, { cwd: '/w', group: 0 })
    store().setHostToken(a.id, 'tok-old-2', { silent: true })
    expect(press.gone()).toBe('login')
  })

  it('guard: the server removed: the window falls back to this computer, another server', () => {
    const a = onA()
    const press = takePress(fakeRoom(primaryScope()).room, { cwd: '/w', group: 0 })
    const w = watch(press)
    store().removeHost(a.id)
    expect(press.gone()).toBe('server')
    expect(w.told).toEqual(['server'])
  })
})

describe('the press: order, stop and what it keeps', () => {
  it('guard: several at once: closed, then server, then sign-in, then workspace', () => {
    const a = onA()
    store().addHost(OTHER)
    const r = fakeRoom(primaryScope())
    const press = takePress(r.room, { cwd: '/w', group: 0 })
    r.moveTo('p1:w2')
    expect(press.gone()).toBe('workspace')
    store().setHostToken(a.id, 'tok-alice-5', { signIn: true })
    expect(press.gone()).toBe('login')
    store().selectHost(store().hosts.find((h) => h.id === 'b')!)
    expect(press.gone()).toBe('server')
    r.close()
    expect(press.gone()).toBe('closed')
  })

  it('guard: onGone tells once, and a stop really stops', () => {
    const a = onA()
    const r = fakeRoom(primaryScope())
    const first = takePress(r.room, { cwd: '/w', group: 0 })
    const once = watch(first)
    r.moveTo('p1:w2')
    r.close()
    expect(once.told).toEqual(['workspace'])
    const r2 = fakeRoom(primaryScope())
    const second = takePress(r2.room, { cwd: '/w', group: 0 })
    // The room's own count of moves listens for as long as the room lives.
    const own = r2.listeners.size
    const stopped = watch(second)
    stopped.stop()
    r2.moveTo('p1:w3')
    store().setHostToken(a.id, 'tok-alice-6', { signIn: true })
    r2.close()
    expect(stopped.told).toEqual([])
    expect(r2.listeners.size).toBe(own)
  })

  it('guard: the press keeps no token', () => {
    const a = onA({ token: 'tok-SECRET-alice' })
    const press = takePress(fakeRoom(primaryScope()).room, { cwd: '/w', group: 0 })
    const kept = JSON.stringify(Object.entries(press).filter(([, v]) => typeof v !== 'function'))
    expect(kept).not.toContain('SECRET')
    expect(loginOn(primaryScope())).not.toContain('SECRET')
    const old = host({ id: 'c', hostname: '10.20.0.7', username: undefined, token: 'tok-SECRET-old' })
    store().addHost(old)
    expect(loginOn(scopeForHost(homeHostKey(old)))).not.toContain('SECRET')
    expect(a.id).toBe('a')
  })
})

describe('the press: edge cases', () => {
  it('guard: a room already closed: told at once, and nothing is left listening', () => {
    onA()
    const r = fakeRoom(primaryScope())
    const press = takePress(r.room, { cwd: '/w', group: 0 })
    r.close()
    const own = r.listeners.size
    const told: GoneReason[] = []
    const subscribe = vi.spyOn(useConnectHostStore, 'subscribe')
    const stop = press.onGone((x) => told.push(x))
    expect(told).toEqual(['closed'])
    expect(subscribe).not.toHaveBeenCalled()
    expect(r.listeners.size).toBe(own)
    stop()
  })

  it('guard: to another workspace and back still counts as another workspace', () => {
    onA()
    const r = fakeRoom(primaryScope())
    const press = takePress(r.room, { cwd: '/w', group: 0 })
    r.moveTo('p1:w2')
    r.moveTo('p1:w1')
    expect(press.gone()).toBe('workspace')
  })

  it('guard: the window’s server: its saved login cleared (what a pinned request sends with) counts', () => {
    const a = onA()
    const press = takePress(fakeRoom(primaryScope()).room, { cwd: '/w', group: 0 })
    store().clearHostToken(a.id)
    expect(press.gone()).toBe('login')
    const b = takePress(fakeRoom(primaryScope()).room, { cwd: '/w', group: 0 })
    store().setHostToken(a.id, 'tok-alice-7', { silent: true })
    store().dropSessionInMemory(a.id)
    expect(b.gone()).toBe('login')
  })

  it('guard: the window’s server: a sign-in that isn’t the automatic one counts, even with no other mark', () => {
    const a = onA()
    const press = takePress(fakeRoom(primaryScope()).room, { cwd: '/w', group: 0 })
    store().setHostToken(a.id, 'tok-alice-8')
    expect(press.gone()).toBe('login')
  })

  it('guard: the sign-in mark moves whenever the press would say another server or sign-in, pinned servers too', () => {
    store().addHost(OTHER)
    const scope = scopeForHost(homeHostKey(OTHER))
    const m0 = signInMark(scope)
    store().setHostToken('b', 'tok-b-9', { silent: true })
    expect(signInMark(scope)).toBe(m0)
    store().setHostToken('b', 'tok-b-10')
    const m1 = signInMark(scope)
    expect(m1).not.toBe(m0)
    store().clearHostToken('b')
    store().setHostToken('b', 'tok-b-11', { silent: true })
    expect(signInMark(scope)).not.toBe(m1)
    expect(signInMark(scope)).not.toContain('tok-')
  })
})

