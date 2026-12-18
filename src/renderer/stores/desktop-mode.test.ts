// Desktop mode's client copy of the shared layout: an op patches the copy at
// once (optimistic, the daemon's rules), the backend's answer replaces it
// when newer, an older answer never wins, and a refused op is rolled back by
// the backend's same-revision answer.

import { beforeEach, describe, expect, it } from 'vitest'
import { desktopKey, memoryDesktopBackend, setDesktopBackend, useDesktopModeStore, type DesktopBackend } from './desktop-mode'
import { emptyDesktopState } from '@/lib/desktop-mode/types'

const KEY = desktopKey('primary', 'p-website:w-1')

beforeEach(() => {
  useDesktopModeStore.setState({ desktops: {} })
  setDesktopBackend(memoryDesktopBackend())
})

describe('desktop-mode store', () => {
  it('keys by server and layout key', () => {
    expect(KEY).toBe('primary|p-website:w-1')
  })

  it('guard: apply patches the copy before the backend answers, then takes its revision', async () => {
    let release: () => void = () => {}
    const gate = new Promise<void>((r) => (release = r))
    const mem = memoryDesktopBackend()
    setDesktopBackend({ load: mem.load, apply: async (k, ops) => (await gate, mem.apply(k, ops)) })
    const done = useDesktopModeStore.getState().apply(KEY, [{ op: 'place', id: 'tab-1', r: [0, 0, 0.5, 0.5] }])
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows['tab-1']).toBeTruthy()
    expect(useDesktopModeStore.getState().desktops[KEY].revision).toBe(0)
    release()
    await done
    expect(useDesktopModeStore.getState().desktops[KEY].revision).toBe(1)
  })

  it('guard: an older snapshot never replaces a newer one', async () => {
    await useDesktopModeStore.getState().apply(KEY, [{ op: 'pin', on: true }])
    useDesktopModeStore.getState().receive(KEY, { state: emptyDesktopState(), revision: 0 })
    expect(useDesktopModeStore.getState().desktops[KEY].state.dockPinned).toBe(true)
  })

  it('a refused op comes back at the same revision and rolls the copy back', async () => {
    const refusing: DesktopBackend = { load: async () => ({ state: emptyDesktopState(), revision: 3 }), apply: async () => ({ state: emptyDesktopState(), revision: 3 }) }
    setDesktopBackend(refusing)
    await useDesktopModeStore.getState().load(KEY)
    await useDesktopModeStore.getState().apply(KEY, [{ op: 'pin', on: true }])
    expect(useDesktopModeStore.getState().desktops[KEY]).toEqual({ state: emptyDesktopState(), revision: 3 })
  })

  it('the memory backend keeps each key apart and counts revisions', async () => {
    const mem = memoryDesktopBackend()
    expect((await mem.apply('a', [{ op: 'pin', on: true }])).revision).toBe(1)
    expect((await mem.apply('a', [{ op: 'pin', on: true }])).revision).toBe(1)
    expect((await mem.load('b')).revision).toBe(0)
  })
})
