// @vitest-environment jsdom
//
// The strip says when the window's buttons may go with the Hidden sidebar
// (macOS): the desktop in front (not under Settings, Zen, another page or
// Overview) and the sidebar away. Pinned, switched to Pictures, parked or
// the mode ending: they are back. Linux and Windows: never.

import { act, cleanup, render } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ chrome: { trafficLightSpacer: true, linuxStoplights: false, windowControls: false } }))
vi.mock('@/lib/desktop-chrome', async (orig) => ({ ...(await orig<typeof import('@/lib/desktop-chrome')>()), getDesktopChrome: () => h.chrome }))
vi.mock('@/lib/titlebar-drag', () => ({ titleBarDragOnMouseDown: () => {}, titleBarOnDoubleClick: () => {}, titleBarOnContextMenu: () => {} }))
vi.mock('@/lib/mac-fullscreen', () => ({ startMacFullscreenWatch: () => {} }))
vi.mock('@/components/TopBar/TrafficLightSpacer', () => ({ default: () => <div data-testid="lights" /> }))
vi.mock('@/components/TopBar/LinuxStoplights', () => ({ default: () => <div data-testid="squares" /> }))
vi.mock('@/components/TopBar/WindowControls', () => ({ default: () => <div data-testid="controls" /> }))
vi.mock('@/stores/settings', async () => {
  const { create } = await import('zustand')
  return { useSettingsStore: create(() => ({ keybindings: {} as Record<string, string>, settingsOpen: false })) }
})
vi.mock('@/lib/zen/zen-view', async (orig) => {
  const { create } = await import('zustand')
  const zen = create(() => ({ on: false }))
  return { ...(await orig<typeof import('@/lib/zen/zen-view')>()), zenShownNow: () => zen.getState().on, useZenShown: () => zen((s) => s.on), __zen: zen }
})
vi.mock('./DesktopOverview', async () => {
  const { create } = await import('zustand')
  return { useDesktopOverviewStore: create(() => ({ open: false })) }
})

import { DesktopSidebarTop } from './DesktopWindowButtons'
import { RailHiddenContext } from '@/components/Layout/rail-hidden'
import { __resetWindowButtonsForTests, windowButtonFacts } from '@/lib/desktop-mode/window-buttons'
import { useSettingsStore } from '@/stores/settings'
import { usePageViewStore } from '@/stores/page-view'
import { useDesktopOverviewStore } from './DesktopOverview'
import * as zenView from '@/lib/zen/zen-view'

const zenStore = (zenView as unknown as { __zen: { setState: (p: { on: boolean }) => void } }).__zen

function Strip({ away }: { away: boolean }): React.JSX.Element {
  return (
    <RailHiddenContext.Provider value={away}>
      <DesktopSidebarTop />
    </RailHiddenContext.Provider>
  )
}

afterEach(() => {
  cleanup()
  __resetWindowButtonsForTests()
  h.chrome = { trafficLightSpacer: true, linuxStoplights: false, windowControls: false }
})

describe('the strip says when the buttons may go (macOS)', () => {
  it('guard: in front and away: both facts; pinned (or Pictures): not away; the mode ending: neither', () => {
    usePageViewStore.setState({ page: 'agents' })
    const r = render(<Strip away />)
    expect(windowButtonFacts()).toMatchObject({ desktop: true, sidebarAway: true })
    r.rerender(<Strip away={false} />)
    expect(windowButtonFacts()).toMatchObject({ desktop: true, sidebarAway: false })
    r.rerender(<Strip away />)
    r.unmount()
    expect(windowButtonFacts()).toMatchObject({ desktop: false, sidebarAway: false })
  })

  it('guard: Settings, Zen, another page or Overview in front: the buttons are back; in front again, away again', () => {
    usePageViewStore.setState({ page: 'agents' })
    render(<Strip away />)
    const parked: Array<[string, () => void, () => void]> = [
      ['Settings', () => useSettingsStore.setState({ settingsOpen: true }), () => useSettingsStore.setState({ settingsOpen: false })],
      ['Zen', () => zenStore.setState({ on: true }), () => zenStore.setState({ on: false })],
      ['another page', () => usePageViewStore.setState({ page: 'projects' }), () => usePageViewStore.setState({ page: 'agents' })],
      ['Overview', () => useDesktopOverviewStore.setState({ open: true }), () => useDesktopOverviewStore.setState({ open: false })],
    ]
    for (const [name, on, off] of parked) {
      act(on)
      expect(windowButtonFacts(), name).toMatchObject({ desktop: false, sidebarAway: false })
      act(off)
      expect(windowButtonFacts(), name).toMatchObject({ desktop: true, sidebarAway: true })
    }
  })

  it('guard: Linux and Windows: never (their buttons stay as they are)', () => {
    usePageViewStore.setState({ page: 'agents' })
    for (const chrome of [{ trafficLightSpacer: false, linuxStoplights: true, windowControls: false }, { trafficLightSpacer: false, linuxStoplights: false, windowControls: true }]) {
      h.chrome = chrome
      render(<Strip away />)
      expect(windowButtonFacts(), JSON.stringify(chrome)).toMatchObject({ desktop: false, sidebarAway: false })
      cleanup()
    }
  })
})
