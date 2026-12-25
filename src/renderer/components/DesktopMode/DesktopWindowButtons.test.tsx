// @vitest-environment jsdom
//
// Desktop mode's window buttons, per system: macOS lights in the sidebar's
// top (the strip tells the lights' controller, and lets go when it goes),
// Linux's squares in the same place, Windows' controls at the top right in
// their own strip (never in the bottom bar), nothing on the web. And the
// grid rules that put the nav under the buttons and widen a collapsed rail.

import { readdirSync, readFileSync } from 'fs'
import { join } from 'path'
import { act, cleanup, render } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ chrome: { trafficLightSpacer: false, linuxStoplights: false, windowControls: false } }))

vi.mock('@/lib/desktop-chrome', async (orig) => ({ ...(await orig<typeof import('@/lib/desktop-chrome')>()), getDesktopChrome: () => h.chrome }))
vi.mock('@/lib/titlebar-drag', () => ({ titleBarDragOnMouseDown: () => {}, titleBarOnDoubleClick: () => {}, titleBarOnContextMenu: () => {} }))
vi.mock('@/components/TopBar/TrafficLightSpacer', () => ({ default: () => <div data-testid="lights" className="k2-stoplight-spacer" /> }))
vi.mock('@/components/TopBar/LinuxStoplights', () => ({ default: () => <div data-testid="squares" /> }))
vi.mock('@/components/TopBar/WindowControls', () => ({ default: () => <div data-testid="controls" /> }))
vi.mock('@/stores/settings', async () => {
  const { create } = await import('zustand')
  return { useSettingsStore: create(() => ({ keybindings: {} as Record<string, string>, settingsOpen: false })) }
})
// Zen shown in this window, by hand.
vi.mock('@/lib/zen/zen-view', async (orig) => {
  const { create } = await import('zustand')
  const zen = create(() => ({ on: false }))
  return { ...(await orig<typeof import('@/lib/zen/zen-view')>()), zenShownNow: () => zen.getState().on, useZenShown: () => zen((s) => s.on), __zen: zen }
})

import { DesktopSidebarTop, desktopLightsPlace } from './DesktopWindowButtons'
import { desktopLightsOn } from '@/lib/desktop-mode/desktop-lights'
import { useSettingsStore } from '@/stores/settings'
import { usePageViewStore } from '@/stores/page-view'
import * as zenView from '@/lib/zen/zen-view'

const zenStore = (zenView as unknown as { __zen: { setState: (p: { on: boolean }) => void } }).__zen

const set = (c: Partial<typeof h.chrome>) => (h.chrome = { trafficLightSpacer: false, linuxStoplights: false, windowControls: false, ...c })

afterEach(() => cleanup())

describe('where the buttons go', () => {
  it('guard: macOS: the lights\' strip, and the lights move into the sidebar while it is drawn', () => {
    set({ trafficLightSpacer: true })
    expect(desktopLightsOn()).toBe(false)
    const { container, getByTestId, unmount } = render(<DesktopSidebarTop />)
    expect(container.querySelector('[data-desktop-sidebar-top]')?.contains(getByTestId('lights'))).toBe(true)
    expect(desktopLightsOn()).toBe(true)
    unmount()
    expect(desktopLightsOn()).toBe(false)
  })

  it('Linux: the square buttons in the same place, and the lights\' source stays off', () => {
    set({ linuxStoplights: true })
    const { container, getByTestId } = render(<DesktopSidebarTop />)
    expect(container.querySelector('[data-desktop-sidebar-top]')?.contains(getByTestId('squares'))).toBe(true)
    expect(desktopLightsOn()).toBe(false)
  })

  it('guard: Windows: the controls in their own strip at the top right, not above the sidebar', () => {
    set({ windowControls: true })
    const { container, getByTestId } = render(<DesktopSidebarTop />)
    expect(container.querySelector('[data-desktop-sidebar-top]')).toBeNull()
    expect(container.querySelector('[data-desktop-window-strip]')?.contains(getByTestId('controls'))).toBe(true)
  })

  it('the web: nothing', () => {
    set({})
    expect(render(<DesktopSidebarTop />).container.innerHTML).toBe('')
  })

  it('guard: the shell is told where the buttons go (data-lights), per system', () => {
    set({ trafficLightSpacer: true })
    expect(desktopLightsPlace()).toBe('sidebar')
    set({ linuxStoplights: true })
    expect(desktopLightsPlace()).toBe('sidebar')
    set({ windowControls: true })
    expect(desktopLightsPlace()).toBe('strip')
    set({})
    expect(desktopLightsPlace()).toBeUndefined()
  })
})

describe('the lights while the desktop is parked', () => {
  it('guard: macOS: under Settings, Zen or another page the lights are not nudged; back on screen they are', () => {
    set({ trafficLightSpacer: true })
    usePageViewStore.setState({ page: 'agents' })
    render(<DesktopSidebarTop />)
    expect(desktopLightsOn()).toBe(true)
    const parked: Array<[string, () => void, () => void]> = [
      ['Settings', () => useSettingsStore.setState({ settingsOpen: true }), () => useSettingsStore.setState({ settingsOpen: false })],
      ['Zen', () => zenStore.setState({ on: true }), () => zenStore.setState({ on: false })],
      ['another page', () => usePageViewStore.setState({ page: 'projects' }), () => usePageViewStore.setState({ page: 'agents' })],
    ]
    for (const [name, on, off] of parked) {
      act(on)
      expect(desktopLightsOn(), name).toBe(false)
      act(off)
      expect(desktopLightsOn(), name).toBe(true)
    }
  })
})

describe('the stylesheets', () => {
  // A :has() on a big container makes WebKit recompute styles on every
  // workspace switch, and so does a <style> inside a repeated component: the
  // mode's look reads attributes React sets instead.
  it('guard: no :has() or !important in any Desktop mode stylesheet, and no <style> in its components', () => {
    const dir = __dirname
    for (const f of readdirSync(dir)) {
      if (/\.css$/.test(f)) expect(readFileSync(join(dir, f), 'utf8').replace(/\/\*[\s\S]*?\*\//g, ''), f).not.toMatch(/:has\(|!important/)
      if (/\.tsx$/.test(f) && !/\.test\./.test(f)) expect(readFileSync(join(dir, f), 'utf8'), f).not.toMatch(/<style[\s>]/)
    }
  })
})

describe('desktop-lights.css', () => {
  const css = readFileSync(join(__dirname, 'desktop-lights.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
  const rules = Array.from(css.matchAll(/([^{}]+)\{([^}]*)\}/g), (m) => ({ sel: m[1].trim(), body: m[2] }))
  const rule = (sel: string): string => rules.find((r) => r.sel === sel)?.body ?? ''

  it('guard: the nav runs to the top under the buttons\' strip, which lies over it, and ends above the full-width bar', () => {
    const nav = rule('[data-desktop-shell][data-lights="sidebar"] > :first-child:is([data-nav-tile], [data-nav-rail], [data-home-rail])')
    expect(nav).toMatch(/grid-area:\s*1 \/ 1 \/ 3 \/ 2/)
    expect(nav).toMatch(/padding-top:\s*var\(--k2-topbar-height, 38px\)/)
    expect(rule('[data-desktop-shell] > [data-desktop-sidebar-top]')).toMatch(/z-index:\s*1/)
  })

  it('guard: a collapsed rail is as wide as the buttons need, never under the rail\'s own 48px', () => {
    expect(rule('[data-desktop-shell][data-lights="sidebar"]')).toMatch(/--k2-rail-w:\s*max\(48px,/)
    // The rails read it, falling back to their own 48px; nothing forces it.
    for (const f of ['../Sidebar/IconRail.tsx', '../Home/HomeIconRail.tsx']) {
      // Home's rail as tiles is the tiles' rail (SidebarTile's TILE_RAIL_WIDTH, the same rule).
      expect(readFileSync(join(__dirname, f), 'utf8'), f).toMatch(/style=\{\{ width: (tiles \? TILE_RAIL_WIDTH : )?`var\(--k2-rail-w, \$\{RAIL_WIDTH\}px\)` \}\}/)
    }
    expect(css).not.toContain('!important')
  })

  it('guard: Windows: the strip across the top of the desktop column, the desktop under it', () => {
    expect(rule('[data-desktop-shell][data-lights="strip"] > [data-desktop-window-strip]')).toMatch(/grid-area:\s*1 \/ 2 \/ 2 \/ 3/)
    expect(rule('[data-desktop-shell][data-lights="strip"] > [data-call-tile-area]')).toMatch(/grid-area:\s*2 \/ 2 \/ 3 \/ 3/)
    // The sidebar ends above the bar, which runs the full width.
    expect(rule('[data-desktop-shell][data-lights="strip"] > :first-child')).toMatch(/grid-area:\s*1 \/ 1 \/ 3 \/ 2/)
    expect(rule('[data-desktop-shell][data-lights="strip"] > [data-desktop-bar]')).toMatch(/grid-area:\s*3 \/ 1 \/ 4 \/ 3/)
  })

  it('every rule is the mode\'s own', () => {
    for (const r of rules) expect(r.sel).toMatch(/\[data-desktop-shell\]/)
  })
})
