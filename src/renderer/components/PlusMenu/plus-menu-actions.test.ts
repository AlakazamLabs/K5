// A pick runs for the press it belongs to: its folder, its column, its
// server; and not at all once the window has moved on.

import { afterEach, describe, expect, it, vi } from 'vitest'

const post = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => undefined) }))
vi.mock('@/lib/daemon-cli', async (orig) => ({ ...(await orig<typeof import('@/lib/daemon-cli')>()), daemonCliPost: post }))

import type { GoneReason, Press } from '@/lib/press'
import type { Room } from '@/stores/room'
import { usePresetsStore } from '@/stores/presets'
import { useToastStore } from '@/stores/toast'
import { runPlusPick } from './plus-menu-actions'

const PRESS_SCOPE = { id: 'host:a' } as unknown as Press['scope']
const PICKS = ['terminal', 'browser', 'design', 'mobile', 'desktop', 'changes', 'preset:claude', 'app:files']

function setup(gone: GoneReason | null = null) {
  const calls: unknown[][] = []
  const spy = (name: string) => (...a: unknown[]) => void calls.push([name, ...a])
  const place = vi.fn()
  const tabs = {
    getState: () => ({ addTabToGroup: spy('terminal'), openUrlInNewTab: spy('browser'), openDesignTab: spy('design'), openMobileTab: spy('mobile'), openDesktopTab: spy('desktop'), openChangesTab: spy('changes') }),
    room: { placeClickedSandboxTab: place },
  }
  const room = { scope: { id: 'live' }, tabs } as unknown as Room
  usePresetsStore.setState({ launchPreset: ((_t: unknown, ...a: unknown[]) => spy('preset')(...a)) as never })
  const state = { gone }
  const press: Press = { scope: PRESS_SCOPE, label: 'Box A', cwd: '/pressed', group: 2, gone: () => state.gone, onGone: () => () => {} }
  // The room has moved on to other values since.
  const target = { group: 0, cwd: '/now', openApp: spy('app') }
  return { calls, room, press, target, state, place }
}

afterEach(() => {
  post.mockReset()
  useToastStore.setState({ toasts: [] })
})

describe('a pick and its press', () => {
  it('guard: opens in the press’s folder and column', async () => {
    const s = setup()
    for (const p of PICKS) await runPlusPick(s.room, p, s.target, { sandbox: false, press: s.press })
    expect(s.calls).toEqual([
      ['terminal', 2, '/pressed'],
      ['browser', '', 2],
      ['design', 2],
      ['mobile', 2],
      ['desktop', 2],
      ['changes', '/pressed', 2],
      ['preset', 'claude', '/pressed', 'tab', 2, s.press],
      ['app', 'app:files'],
    ])
  })

  it('guard: does nothing at all once the press is gone', async () => {
    for (const why of ['closed', 'server', 'login', 'workspace'] as const) {
      const s = setup(why)
      for (const p of PICKS) await runPlusPick(s.room, p, s.target, { sandbox: false, press: s.press })
      await runPlusPick(s.room, 'preset:claude', s.target, { sandbox: true, press: s.press })
      expect([why, s.calls, post.mock.calls]).toEqual([why, [], []])
    }
  })

  it('guard: a sandbox is asked of the press’s server, and its tab is placed only where it was asked for', async () => {
    const s = setup()
    post.mockResolvedValue({ sessionId: 's1', agentName: 'claude-1' })
    await runPlusPick(s.room, 'preset:claude', s.target, { sandbox: true, press: s.press })
    expect(post.mock.calls[0]).toEqual([PRESS_SCOPE, 'sandbox/open', { project_path: '/pressed', preset_id: 'claude' }])
    expect(s.place).toHaveBeenCalledWith({ groupIndex: 2, cwd: '/pressed', sessionId: 's1', agentName: 'claude-1' })
    post.mockImplementation(async () => {
      s.state.gone = 'workspace'
      return { sessionId: 's2', agentName: 'claude-2' }
    })
    await runPlusPick(s.room, 'preset:claude', s.target, { sandbox: true, press: s.press })
    expect(s.place).toHaveBeenCalledTimes(1)
    expect(useToastStore.getState().toasts.map((t) => t.message)).toEqual(['Opened claude-2 in a sandbox on Box A.'])
  })

  it('without a press, as before: the target’s folder and column', async () => {
    const s = setup()
    await runPlusPick(s.room, 'terminal', s.target, { sandbox: false })
    expect(s.calls).toEqual([['terminal', 0, '/now']])
  })
})
