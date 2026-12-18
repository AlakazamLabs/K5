// Desktop mode stacking (each client's own): a raise puts a window on top
// and focuses it; a window someone else placed arrives just below this
// client's focused window and never takes focus; gone windows leave; the
// order is kept in this computer's storage.

import { beforeEach, describe, expect, it } from 'vitest'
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
