// @vitest-environment jsdom
//
// Desktop mode's window buttons, per system: macOS lights in the sidebar's
// top (the strip tells the lights' controller, and lets go when it goes),
// Linux's squares in the same place, Windows' controls at the top right in
// their own strip (never in the bottom bar), nothing on the web. And the
// grid rules that put the nav under the buttons and widen a collapsed rail.

import { readdirSync, readFileSync } from 'fs'
import { join } from 'path'
import { cleanup, render } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ chrome: { trafficLightSpacer: false, linuxStoplights: false, windowControls: false } }))

vi.mock('@/lib/desktop-chrome', () => ({ getDesktopChrome: () => h.chrome }))
vi.mock('@/lib/titlebar-drag', () => ({ titleBarDragOnMouseDown: () => {}, titleBarOnDoubleClick: () => {}, titleBarOnContextMenu: () => {} }))
vi.mock('@/components/TopBar/TrafficLightSpacer', () => ({ default: () => <div data-testid="lights" className="k2-stoplight-spacer" /> }))
vi.mock('@/components/TopBar/LinuxStoplights', () => ({ default: () => <div data-testid="squares" /> }))
vi.mock('@/components/TopBar/WindowControls', () => ({ default: () => <div data-testid="controls" /> }))

import { DesktopSidebarTop, desktopLightsPlace } from './DesktopWindowButtons'
import { desktopLightsOn } from '@/lib/desktop-mode/desktop-lights'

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

  it('guard: the nav runs to the top under the buttons\' strip, which lies over it', () => {
    const nav = rule('[data-desktop-shell][data-lights="sidebar"] > :first-child:is([data-nav-tile], [data-nav-rail], [data-home-rail])')
    expect(nav).toMatch(/grid-area:\s*1 \/ 1 \/ 4 \/ 2/)
    expect(nav).toMatch(/padding-top:\s*var\(--k2-topbar-height, 38px\)/)
    expect(rule('[data-desktop-shell] > [data-desktop-sidebar-top]')).toMatch(/z-index:\s*1/)
  })

  it('guard: a collapsed rail is as wide as the buttons need, never under the rail\'s own 48px', () => {
    expect(rule('[data-desktop-shell][data-lights="sidebar"]')).toMatch(/--k2-rail-w:\s*max\(48px,/)
    // The rails read it, falling back to their own 48px; nothing forces it.
    for (const f of ['../Sidebar/IconRail.tsx', '../Home/HomeIconRail.tsx']) {
      expect(readFileSync(join(__dirname, f), 'utf8'), f).toContain('style={{ width: `var(--k2-rail-w, ${RAIL_WIDTH}px)` }}')
    }
    expect(css).not.toContain('!important')
  })

  it('guard: Windows: the strip across the top of the desktop column, the desktop under it', () => {
    expect(rule('[data-desktop-shell][data-lights="strip"] > [data-desktop-window-strip]')).toMatch(/grid-area:\s*1 \/ 2 \/ 2 \/ 3/)
    expect(rule('[data-desktop-shell][data-lights="strip"] > [data-call-tile-area]')).toMatch(/grid-area:\s*2 \/ 2 \/ 3 \/ 3/)
  })

  it('every rule is the mode\'s own', () => {
    for (const r of rules) expect(r.sel).toMatch(/\[data-desktop-shell\]/)
  })
})
