// The app starts the ended-session listener (boot-app-stores.ts, which
// App.tsx calls for every window: the main one, a tab's or an agent's
// window of its own, the hosted web page), and only once: without it
// nothing kept for an ended login would ever be cleared.

import { describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/stores/panels', () => ({ bootPanels: vi.fn() }))
vi.mock('@/stores/sidebar', () => ({ bootSidebar: vi.fn() }))
vi.mock('@/stores/timer', () => ({ bootTimer: vi.fn() }))

import { hostPool } from '@/lib/host-pool-instance'
import { bootAppStores } from '@/boot-app-stores'
import { bootSessionEnd } from './session-end'

describe('the ended-session listener', () => {
  it('guard: the app’s boot starts it; a second boot adds no second listener', () => {
    const listen = vi.spyOn(hostPool, 'onSessionChange')
    bootAppStores()
    expect(listen).toHaveBeenCalledTimes(1)
    bootAppStores()
    bootSessionEnd()
    expect(listen).toHaveBeenCalledTimes(1)
  })
})
