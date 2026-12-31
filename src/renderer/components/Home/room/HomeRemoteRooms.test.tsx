// @vitest-environment jsdom
// Home M4 — remote rooms inside Home's main area: the failure gate's states
// render over the room (MS45), a usable room has no bar of its own (the top
// bar follows its server, 0.43.2), an older server's room shows a View only
// notice with a Switch to {server} button (Z3/Z5), and only hot rooms are
// mounted (MS24).

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
// The room's components are the Agents page's own; here a stub stands in
// for the terminal area so the test is about the shell around it.
vi.mock('@/components/Terminal/TerminalArea', () => ({
  TerminalArea: ({ cwd }: { cwd: string }) => <div data-stub-terminal-area={cwd} />,
}))

import { act } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { createStore } from 'zustand/vanilla'
import { HomeRemoteRooms, roomTabsView, roomViewState } from './HomeRemoteRooms'
import { homeRooms, useHomeRoomsStore, type HomeRoomEntry } from '@/stores/home-rooms'
import { DEFAULT_ROOM_TIER_CONFIG, roomTiers } from '@/lib/room-tiers'
import { hostPool } from '@/lib/host-pool-instance'
import type { HostEntry } from '@/lib/host-pool'
import { usePageViewStore } from '@/stores/page-view'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import type { PinnedRoom } from '@/stores/room'
import type { PresenceView } from '@/stores/server-view'
import { PRODUCT_NAME } from '@/lib/brand'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const KEY = 'b.k2.dev'
const B: ConnectHost = {
  id: 'id-b',
  label: 'Box B',
  hostname: 'b.k2.dev',
  port: 443,
  secure: true,
  token: 'tok',
  remember: false,
  lastConnectedAt: null,
}

function poolEntry(patch: Partial<HostEntry>): HostEntry {
  return {
    hostKey: KEY,
    saved: true,
    hostId: 'id-b',
    reach: 'live',
    boot: { phase: 'ready', ready: true, version: '0.41.6', protocol: 1, instanceId: 'i1', features: [], at: 1 },
    auth: 'ok',
    authNote: null,
    role: 'member',
    presence: null,
    offlineStreak: 0,
    checkedAt: null,
    ...patch,
  }
}

const presence = createStore<PresenceView>(() => ({ roster: [], supported: true }))

function fakeRoom(readOnly = false): PinnedRoom {
  return {
    key: `${KEY}|pb:pb-ws`,
    isPrimary: false,
    readOnly,
    scope: readOnly
      ? { id: `host:${KEY}`, hostKey: KEY, label: 'Box B', isRemote: true, isPrimary: false, viewOnly: true }
      : { id: `host:${KEY}`, hostKey: KEY, label: 'Box B', isRemote: true, isPrimary: false, remoteRoom: true },
    presence,
    cwd: () => '/srv/anna',
  } as unknown as PinnedRoom
}

function openEntry(room: PinnedRoom): HomeRoomEntry {
  return {
    address: `anna::${KEY}`,
    hostKey: KEY,
    label: 'Anna',
    phase: 'open',
    error: null,
    room,
    access: room.readOnly ? 'view-older-server' : 'use',
    generation: 1,
  }
}

let container: HTMLDivElement
let root: Root

function render(): void {
  act(() => {
    root.render(<HomeRemoteRooms />)
  })
}

beforeEach(() => {
  container = document.createElement('div')
  document.body.appendChild(container)
  root = createRoot(container)
  useConnectHostStore.setState({ hosts: [B], activeHost: 'local' } as never)
  usePageViewStore.getState().setPage('home')
  presence.setState({ roster: [], supported: true })
})

afterEach(() => {
  act(() => root.unmount())
  container.remove()
  // Forget the rooms and restore the numbers (dispose would also drop the
  // Home rooms manager's own tier listener).
  useHomeRoomsStore.setState({ entries: {}, shown: null })
  for (const key of Object.keys(roomTiers.store.getState().rooms)) roomTiers.close(key)
  roomTiers.reconfigure({ ...DEFAULT_ROOM_TIER_CONFIG })
  hostPool.store.setState({ entries: {} })
})

function showRoom(room: PinnedRoom): void {
  const entry = openEntry(room)
  useHomeRoomsStore.setState({ entries: { [entry.address]: entry }, shown: entry.address })
  roomTiers.show(room.key)
}

function q(sel: string): Element {
  const el = container.querySelector(sel)
  if (!el) throw new Error(`no element for ${sel}\n${container.innerHTML}`)
  return el
}

describe('remote rooms in Home (M4)', () => {
  it('a live server: the usable room renders with no room bar, no notice and no failure banner (M5, 0.43.2)', () => {
    hostPool.store.setState({ entries: { [KEY]: poolEntry({}) } })
    showRoom(fakeRoom())
    render()
    const shell = q(`[data-home-room="anna::${KEY}"]`)
    expect(q('[data-stub-terminal-area]').getAttribute('data-stub-terminal-area')).toBe('/srv/anna')
    // The top bar names the room's server; the room has no bar of its own.
    expect(container.querySelector('[data-room-bar]')).toBe(null)
    expect(container.querySelector('[data-room-notice]')).toBe(null)
    expect(container.querySelector('[data-room-chip]')).toBe(null)
    expect(container.querySelector('[data-room-server]')).toBe(null)
    expect(container.querySelector('[data-room-note]')).toBe(null)
    expect(container.querySelector('[data-room-switch]')).toBe(null)
    expect(container.querySelector('[data-room-failure]')).toBe(null)
    expect(container.textContent).not.toContain('Remote room')
    expect(container.textContent).not.toContain('Anna on Box B')
    // Nothing sits above the terminal area: it is the room's first row.
    const column = shell.querySelector('[data-stub-terminal-area]')?.parentElement?.parentElement
    if (!column) throw new Error('no room column around the terminal area')
    expect(column.children).toHaveLength(1)
  })

  it('an older server: the room says View only and why, with a Switch to button that switches this window to B (MS43, Z5)', () => {
    hostPool.store.setState({ entries: { [KEY]: poolEntry({}) } })
    const pickHost = vi.fn()
    useConnectHostStore.setState({ pickHost } as never)
    showRoom(fakeRoom(true))
    render()
    expect(container.querySelector('[data-room-bar]')).toBe(null)
    expect(container.querySelector('[data-room-server]')).toBe(null)
    expect(q(`[data-home-room="anna::${KEY}"] [data-room-notice]`).getAttribute('data-room-access')).toBe('view-older-server')
    expect(q('[data-room-chip]').textContent).toBe('View only')
    expect(q('[data-room-note]').textContent).toBe(`Box B runs ${PRODUCT_NAME} 0.41.6, which can\u2019t save this room\u2019s tabs safely.`)
    const button = q('[data-room-switch]') as HTMLButtonElement
    expect(button.textContent).toBe('Switch to Box B')
    expect(pickHost).not.toHaveBeenCalled()
    act(() => button.click())
    expect(pickHost).toHaveBeenCalledTimes(1)
    expect(pickHost.mock.calls[0][0]).toBe(B)
  })

  it('the room carries no people strip of its own: the top bar shows that server’s people (R7, 0.43.2)', () => {
    hostPool.store.setState({ entries: { [KEY]: poolEntry({}) } })
    presence.setState({
      roster: [
        { user: 'rosita', role: 'owner', workspaces: ['/srv/anna'] },
        { user: 'anna', role: 'member', workspaces: ['/srv/anna/.worktrees/x'] },
      ] as never,
      supported: true,
    })
    showRoom(fakeRoom())
    render()
    expect(container.querySelector('[data-room-people]')).toBe(null)
    expect(container.querySelector('[data-room-bar]')).toBe(null)
  })

  for (const [name, patch, kind, action] of [
    ['offline', { reach: 'offline' as const }, 'offline', 'retry'],
    ['restarting', { reach: 'starting' as const }, 'restarting', 'retry'],
    ['kicked', { auth: 'kicked' as const }, 'kicked', 'sign-in'],
    ['sign-in needed', { auth: 'signin-required' as const }, 'signin-required', 'sign-in'],
    ['too old', { boot: { phase: 'ready', ready: true, version: '0.40.30', protocol: 1, instanceId: 'i', features: [], at: 1 } }, 'version-too-old', 'open-server'],
  ] as const) {
    it(`${name}: the banner shows over the room's last frame, dimmed with input off`, () => {
      hostPool.store.setState({ entries: { [KEY]: poolEntry(patch as Partial<HostEntry>) } })
      showRoom(fakeRoom())
      render()
      const shell = q(`[data-home-room="anna::${KEY}"]`)
      expect(q(`[data-home-room="anna::${KEY}"] [data-room-failure]`).getAttribute('data-room-failure')).toBe(kind)
      expect(q('[data-room-failure-action]').getAttribute('data-room-failure-action')).toBe(action)
      const frame = q('[data-room-failing] [aria-disabled="true"]')
      expect(frame.hasAttribute('inert')).toBe(true)
      expect(frame.querySelector('[data-stub-terminal-area]')).not.toBe(null)
      expect(shell.contains(frame)).toBe(true)
      expect(container.querySelector('[data-room-bar]')).toBe(null)
    })
  }

  it('a row that could not open shows the gate and a Retry inside Home', () => {
    hostPool.store.setState({ entries: { [KEY]: poolEntry({ reach: 'offline' }) } })
    const entry: HomeRoomEntry = {
      address: `anna::${KEY}`,
      hostKey: KEY,
      label: 'Anna',
      phase: 'error',
      error: 'connection refused',
      room: null,
      access: null,
      generation: 0,
    }
    useHomeRoomsStore.setState({ entries: { [entry.address]: entry }, shown: entry.address })
    render()
    expect(q(`[data-home-room-phase="error"] [data-room-failure]`).getAttribute('data-room-failure')).toBe('offline')
    expect(container.textContent).toContain('Couldn’t open Anna: connection refused')
  })

  it('guard: a server that did not answer in time: the reason, Retry and Switch to, and no retry by itself', () => {
    hostPool.store.setState({ entries: { [KEY]: poolEntry({}) } })
    const pickHost = vi.fn()
    useConnectHostStore.setState({ pickHost } as never)
    const retry = vi.spyOn(homeRooms, 'retry').mockResolvedValue(null)
    const entry: HomeRoomEntry = {
      address: `anna::${KEY}`,
      hostKey: KEY,
      label: 'Anna',
      phase: 'error',
      error: 'Box B didn’t answer in time.',
      timedOut: true,
      room: null,
      access: null,
      generation: 0,
    }
    useHomeRoomsStore.setState({ entries: { [entry.address]: entry }, shown: entry.address })
    render()
    expect(container.textContent).toContain('Couldn’t open Anna: Box B didn’t answer in time.')
    expect(retry).not.toHaveBeenCalled()
    const buttons = [...container.querySelectorAll('[data-home-room-phase="error"] button')].map((b) => b.textContent)
    expect(buttons).toEqual(['Retry', 'Switch to Box B'])
    expect([...container.querySelectorAll('[data-home-room-phase="error"] button')].map((b) => b.getAttribute('data-k2-chamfer'))).toEqual(['control', 'control'])
    act(() => (q('[data-room-timeout-switch]') as HTMLButtonElement).click())
    expect(pickHost).toHaveBeenCalledTimes(1)
    expect(pickHost.mock.calls[0][0]).toBe(B)
    retry.mockRestore()
  })

  it('guard: an error tries again when the server’s failure goes away, once; never in a loop while the server is fine', () => {
    hostPool.store.setState({ entries: { [KEY]: poolEntry({ reach: 'offline' }) } })
    const retry = vi.spyOn(homeRooms, 'retry').mockResolvedValue(null)
    const entry: HomeRoomEntry = {
      address: `anna::${KEY}`,
      hostKey: KEY,
      label: 'Anna',
      phase: 'error',
      error: 'connection refused',
      timedOut: false,
      room: null,
      access: null,
      generation: 0,
    }
    useHomeRoomsStore.setState({ entries: { [entry.address]: entry }, shown: entry.address })
    render()
    expect(retry).not.toHaveBeenCalled()
    act(() => hostPool.store.setState({ entries: { [KEY]: poolEntry({}) } }))
    expect(retry).toHaveBeenCalledTimes(1)
    // The retry failed again with the server fine: the error stays for the
    // person's Retry (the store's own tries are spent), no new try.
    act(() => useHomeRoomsStore.setState({ entries: { [entry.address]: { ...entry, phase: 'resolving', error: null } } }))
    act(() => useHomeRoomsStore.setState({ entries: { [entry.address]: { ...entry } } }))
    expect(retry).toHaveBeenCalledTimes(1)
    retry.mockRestore()
  })

  it('guard: moving from a row whose server failed to a row of a fine server is not that server coming back', () => {
    const C: ConnectHost = { ...B, id: 'id-c', label: 'Box C', hostname: 'c.k2.dev' }
    useConnectHostStore.setState({ hosts: [B, C] } as never)
    hostPool.store.setState({
      entries: { [KEY]: poolEntry({ reach: 'offline' }), 'c.k2.dev': { ...poolEntry({}), hostKey: 'c.k2.dev', hostId: 'id-c' } },
    })
    const retry = vi.spyOn(homeRooms, 'retry').mockResolvedValue(null)
    const base = { phase: 'error' as const, error: 'x', timedOut: false, room: null, access: null, generation: 0 }
    const a: HomeRoomEntry = { ...base, address: `anna::${KEY}`, hostKey: KEY, label: 'Anna' }
    const c: HomeRoomEntry = { ...base, address: 'carl::c.k2.dev', hostKey: 'c.k2.dev', label: 'Carl' }
    useHomeRoomsStore.setState({ entries: { [a.address]: a, [c.address]: c }, shown: a.address })
    render()
    act(() => useHomeRoomsStore.setState({ shown: c.address }))
    expect(retry).not.toHaveBeenCalled()
    retry.mockRestore()
  })

  it('guard: what the room’s view says: shown, certainly missing, or not sure (never a guess from words)', () => {
    const el = document.createElement('div')
    const sized = (e: HTMLElement): void => {
      e.getBoundingClientRect = () => ({ x: 0, y: 0, left: 0, top: 0, right: 300, bottom: 200, width: 300, height: 200, toJSON: () => ({}) }) as DOMRect
    }
    const pane = (tabId: string, html: string): HTMLElement => {
      const p = document.createElement('div')
      p.setAttribute('data-pane-group-id', `pg-${tabId}`)
      p.setAttribute('data-tab-id', tabId)
      p.innerHTML = html
      el.appendChild(p)
      return p
    }
    expect(roomViewState(el, { count: 0, active: null })).toBe('shown')
    // Tabs but none active (a layout without activeTabId): not sure.
    expect(roomViewState(el, { count: 11, active: null })).toBe('uncertain')
    // The active tab's pane missing, or without a size: certain.
    expect(roomViewState(el, { count: 11, active: { tabId: 't5', kind: 'terminal' } })).toBe('missing')
    const t5 = pane('t5', '')
    expect(roomViewState(el, { count: 11, active: { tabId: 't5', kind: 'terminal' } })).toBe('missing')
    sized(t5)
    expect(roomViewState(el, { count: 11, active: { tabId: 't5', kind: 'terminal' } })).toBe('shown')
    // A chat pane that hosts a live terminal (a canvas, no text): shown.
    const t1 = pane('t1', '<div data-pane-tab-bar="">Chat</div><div data-terminal-container=""><canvas></canvas></div>')
    sized(t1)
    expect(roomViewState(el, { count: 11, active: { tabId: 't1', kind: 'agent' } })).toBe('shown')
    // Its first real words, whatever they are: shown.
    t1.innerHTML = '<div data-pane-tab-bar="">Chat</div><p>Starting the build now</p>'
    expect(roomViewState(el, { count: 11, active: { tabId: 't1', kind: 'agent' } })).toBe('shown')
    t1.innerHTML = '<div data-pane-tab-bar="">Chat</div><p>Loading the config</p>'
    expect(roomViewState(el, { count: 11, active: { tabId: 't1', kind: 'agent' } })).toBe('shown')
    // Looks empty (only its tab bar): not sure, never certain.
    t1.innerHTML = '<div data-pane-tab-bar="">Chat</div><div></div>'
    expect(roomViewState(el, { count: 11, active: { tabId: 't1', kind: 'agent' } })).toBe('uncertain')
  })

  it('guard: the Chat tab showing another session (Sessions in the Thread): that body on screen counts, not the hidden Chat body', () => {
    const el = document.createElement('div')
    // TabBodies: the Chat body hidden, the swapped session's body shown.
    el.innerHTML =
      '<div data-tab-id="t1" style="display:none"><div data-pane-group-id="pg-t1" data-tab-id="t1"></div></div>' +
      '<div data-tab-id="t12" data-sessions-swapped=""><div data-pane-group-id="pg-t12" data-tab-id="t12"><div data-terminal-container=""><canvas></canvas></div></div></div>'
    const swapped = el.querySelector('[data-pane-group-id="pg-t12"]') as HTMLElement
    swapped.getBoundingClientRect = () => ({ x: 0, y: 0, left: 0, top: 0, right: 300, bottom: 200, width: 300, height: 200, toJSON: () => ({}) }) as DOMRect
    expect(roomViewState(el, { count: 12, active: { tabId: 't1', kind: 'agent' } })).toBe('shown')
  })

  it('guard: an active tab in a split column (an extra group) is found', () => {
    const tab = (id: string, type: string) => ({ id, mosaicTree: `pg-${id}`, paneGroups: new Map([[`pg-${id}`, { id: `pg-${id}`, items: [{ id: `i-${id}`, type }], activeItemIndex: 0 }]]) })
    const view = roomTabsView({
      tabs: { getState: () => ({ tabs: [tab('t1', 'agent')], extraGroups: [{ tabs: [tab('t5', 'terminal')], activeTabId: 't5' }], activeTabId: 't5' }) },
    } as never)
    expect(view).toEqual({ count: 2, active: { tabId: 't5', kind: 'terminal' } })
    const onlySplit = roomTabsView({
      tabs: { getState: () => ({ tabs: [], extraGroups: [{ tabs: [tab('t5', 'terminal')], activeTabId: 't5' }], activeTabId: null }) },
    } as never)
    expect(onlySplit).toEqual({ count: 1, active: { tabId: 't5', kind: 'terminal' } })
  })

  it('guard: while the server’s own failure (sign in, offline) has the room, neither the cover nor the bar shows over it', () => {
    hostPool.store.setState({ entries: { [KEY]: poolEntry({ reach: 'offline' }) } })
    const room = fakeRoom()
    roomTiers.show(room.key)
    const entry: HomeRoomEntry = { ...openEntry(room), stalled: true }
    useHomeRoomsStore.setState({ entries: { [entry.address]: entry }, shown: entry.address })
    render()
    expect(container.querySelector('[data-room-failure]')).not.toBe(null)
    expect(container.querySelector('[data-home-room-stalled]')).toBe(null)
    act(() => useHomeRoomsStore.setState({ entries: { [entry.address]: { ...entry, stalled: false, quiet: true } } }))
    expect(container.querySelector('[data-home-room-quiet]')).toBe(null)
  })

  it('guard: the room on screen tells homeRooms once something shows; a hidden room is not watched', () => {
    hostPool.store.setState({ entries: { [KEY]: poolEntry({}) } })
    const markShown = vi.spyOn(homeRooms, 'markShown').mockImplementation(() => {})
    const room = { ...fakeRoom(), tabs: { getState: () => ({ tabs: [], extraGroups: [], activeTabId: null }) } } as unknown as PinnedRoom
    const entry: HomeRoomEntry = { ...openEntry(room), tabsReady: true }
    roomTiers.show(room.key)
    useHomeRoomsStore.setState({ entries: { [entry.address]: entry }, shown: null })
    render()
    expect(markShown).not.toHaveBeenCalled()
    act(() => useHomeRoomsStore.setState({ shown: entry.address }))
    expect(markShown).toHaveBeenCalledWith(entry.address)
    markShown.mockRestore()
  })

  it('guard: a stalled room shows why over it, with Retry and Switch to', () => {
    hostPool.store.setState({ entries: { [KEY]: poolEntry({}) } })
    const room = fakeRoom()
    roomTiers.show(room.key)
    const entry: HomeRoomEntry = { ...openEntry(room), stalled: true }
    useHomeRoomsStore.setState({ entries: { [entry.address]: entry }, shown: entry.address })
    render()
    const view = q('[data-home-room-stalled]')
    expect(view.textContent).toContain('Couldn’t show Anna: its tabs didn’t load in time.')
    expect([...view.querySelectorAll('button')].map((b) => b.textContent)).toEqual(['Retry', 'Switch to Box B'])
    // The look's own control shape (Terminal's cut corners, the focus ring along them) and hover.
    expect([...view.querySelectorAll('button')].map((b) => b.getAttribute('data-k2-chamfer'))).toEqual(['control', 'control'])
    expect([...view.querySelectorAll('button')].every((b) => !b.className.includes('white/[0.05]'))).toBe(true)
    act(() => useHomeRoomsStore.setState({ entries: { [entry.address]: { ...entry, stalled: false, shown: true } } }))
    expect(container.querySelector('[data-home-room-stalled]')).toBe(null)
  })

  it('guard: not sure, the room stays usable: a slim bar at its edge, gone once something shows', () => {
    hostPool.store.setState({ entries: { [KEY]: poolEntry({}) } })
    const room = fakeRoom()
    roomTiers.show(room.key)
    const entry: HomeRoomEntry = { ...openEntry(room), quiet: true }
    useHomeRoomsStore.setState({ entries: { [entry.address]: entry }, shown: entry.address })
    render()
    expect(container.querySelector('[data-home-room-stalled]')).toBe(null)
    const bar = q('[data-home-room-quiet]')
    expect(bar.textContent).toContain('Nothing here yet?')
    expect([...bar.querySelectorAll('button')].map((b) => b.textContent)).toEqual(['Retry', 'Switch to Box B'])
    expect([...bar.querySelectorAll('button')].map((b) => b.getAttribute('data-k2-chamfer'))).toEqual(['control', 'control'])
    // The room is still there under it.
    expect(q('[data-stub-terminal-area]')).toBeTruthy()
    act(() => useHomeRoomsStore.setState({ entries: { [entry.address]: { ...entry, quiet: false, shown: true } } }))
    expect(container.querySelector('[data-home-room-quiet]')).toBe(null)
  })

  it('a warm room is not mounted (its grids are closed); a hidden hot room is mounted but hidden', () => {
    hostPool.store.setState({ entries: { [KEY]: poolEntry({}) } })
    const room = fakeRoom()
    showRoom(room)
    useHomeRoomsStore.setState({ shown: null })
    roomTiers.hide(room.key)
    render()
    const hidden = q(`[data-home-room="anna::${KEY}"]`) as HTMLElement
    expect(hidden.style.display).toBe('none')
    expect(hidden.getAttribute('aria-hidden')).toBe('true')

    act(() => {
      roomTiers.reconfigure({ hotGraceMs: 0 })
    })
    expect(roomTiers.tier(room.key)).toBe('warm')
    expect(container.querySelector('[data-home-room]')).toBe(null)
  })

  it('not on Home: no remote room is shown', () => {
    hostPool.store.setState({ entries: { [KEY]: poolEntry({}) } })
    showRoom(fakeRoom())
    usePageViewStore.getState().setPage('agents')
    render()
    const shell = q(`[data-home-room="anna::${KEY}"]`) as HTMLElement
    expect(shell.style.display).toBe('none')
  })
})
