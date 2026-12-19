// Desktop mode stacking (each client's own): a raise puts a window on top
// and focuses it; a window someone else placed arrives just below this
// client's focused window and never takes focus; gone windows leave; the
// order is kept in this computer's storage, per server; a host switch drops
// the window server's stacks.

import { beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ host: 'local', hostChange: [] as Array<() => void> }))
vi.mock('@/stores/connect-host', () => ({
  onActiveHostChange: (fn: () => void) => (h.hostChange.push(fn), () => {}),
  useConnectHostStore: { getState: () => ({ activeHost: h.host }) },
}))
vi.mock('@/lib/host-key', () => ({ homeHostKey: (host: string) => host }))

import { arrived, raised, reconciled, useDesktopStackingStore } from './desktop-stacking'

const memory = new Map<string, string>()
globalThis.localStorage = {
  getItem: (k: string) => memory.get(k) ?? null,
  setItem: (k: string, v: string) => void memory.set(k, v),
  removeItem: (k: string) => void memory.delete(k),
  clear: () => memory.clear(),
  key: () => null,
  length: 0,
} as Storage

beforeEach(() => {
  h.host = 'local'
  memory.clear()
  useDesktopStackingStore.setState({ stacks: {} })
})

describe('desktop stacking', () => {
  it('a raise goes on top and takes focus', () => {
    expect(raised({ order: ['a', 'b', 'c'], focused: 'c' }, 'a')).toEqual({ order: ['b', 'c', 'a'], focused: 'a' })
  })

  it('guard: an arrival lands just below the focused window and leaves focus alone', () => {
    expect(arrived({ order: ['a', 'b', 'c'], focused: 'b' }, 'n')).toEqual({ order: ['a', 'n', 'b', 'c'], focused: 'b' })
    expect(arrived({ order: ['a'], focused: null }, 'n')).toEqual({ order: ['a', 'n'], focused: null })
  })

  it('reconcile keeps live ids, drops gone ones and their focus', () => {
    expect(reconciled({ order: ['a', 'b', 'c'], focused: 'c' }, ['a', 'b', 'd'])).toEqual({ order: ['a', 'b', 'd'], focused: null })
  })

  it('guard: kept per workspace on this computer', () => {
    const st = useDesktopStackingStore.getState()
    st.reconcile('k1', ['a', 'b'])
    st.raise('k1', 'a')
    useDesktopStackingStore.setState({ stacks: {} })
    expect(useDesktopStackingStore.getState().get('k1')).toEqual({ order: ['b', 'a'], focused: 'a' })
    expect(useDesktopStackingStore.getState().get('k2')).toEqual({ order: [], focused: null })
  })
})

describe('desktop stacking per server', () => {
  it('guard: the window server\'s stacks are stored under its host key, and two servers never share one', () => {
    const st = useDesktopStackingStore.getState()
    st.reconcile('primary|p:w', ['a', 'b'])
    st.raise('primary|p:w', 'a')
    const keys = [...memory.keys()]
    expect(keys.some((k) => k.includes('local'))).toBe(true)
    expect(keys.some((k) => k.includes('primary'))).toBe(false)
    h.host = 'notes.example.k2.dev'
    for (const fn of h.hostChange) fn()
    useDesktopStackingStore.getState().reconcile('primary|p:w', ['c'])
    useDesktopStackingStore.getState().raise('primary|p:w', 'c')
    const local = [...memory.keys()].filter((k) => k.includes('local'))
    const other = [...memory.keys()].filter((k) => k.includes('notes.example.k2.dev'))
    expect(local).toHaveLength(1)
    expect(other).toHaveLength(1)
    expect(JSON.parse(memory.get(local[0])!)).toEqual({ order: ['b', 'a'], focused: 'a' })
    expect(JSON.parse(memory.get(other[0])!)).toEqual({ order: ['c'], focused: 'c' })
  })

  it('guard: a host switch drops the window server\'s stacks; another server\'s stay', () => {
    const st = useDesktopStackingStore.getState()
    st.reconcile('primary|p:w', ['a'])
    st.reconcile('host:other.example.k2.dev|p:w', ['x'])
    expect(h.hostChange.length).toBeGreaterThan(0)
    h.host = 'notes.example.k2.dev'
    for (const fn of h.hostChange) fn()
    expect(Object.keys(useDesktopStackingStore.getState().stacks)).toEqual(['host:other.example.k2.dev|p:w'])
    // The new server has no saved order of its own.
    expect(useDesktopStackingStore.getState().get('primary|p:w')).toEqual({ order: [], focused: null })
  })
})
