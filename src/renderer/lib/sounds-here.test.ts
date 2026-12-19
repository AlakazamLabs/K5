// @vitest-environment jsdom
// "Agent sounds on this computer" is one switch for the whole computer: a
// change in one window reaches the others at once (the `storage` event).

import { describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))

import { LS_SOUNDS_HERE } from './sounds-here'
import { useSettingsStore } from '@/stores/settings'

/** What this window sees when another one writes. */
function anotherWindowWrites(value: string | null): void {
  if (value === null) window.localStorage.removeItem(LS_SOUNDS_HERE)
  else window.localStorage.setItem(LS_SOUNDS_HERE, value)
  window.dispatchEvent(new StorageEvent('storage', { key: LS_SOUNDS_HERE, newValue: value }))
}

describe('Agent sounds on this computer', () => {
  it('follows a change made in another window, both ways', () => {
    expect(useSettingsStore.getState().soundsHere).toBe(true)
    anotherWindowWrites('false')
    expect(useSettingsStore.getState().soundsHere).toBe(false)
    anotherWindowWrites('true')
    expect(useSettingsStore.getState().soundsHere).toBe(true)
  })

  it('another key’s change is nothing to it', () => {
    useSettingsStore.setState({ soundsHere: false })
    window.dispatchEvent(new StorageEvent('storage', { key: 'k2.other', newValue: 'x' }))
    expect(useSettingsStore.getState().soundsHere).toBe(false)
  })
})
