// @vitest-environment jsdom
//
// Desktop mode's window buttons, per system: macOS lights in the window's
// top left corner, above the sidebar (in its strip, the top bar's place),
// Linux's squares in the same place, Windows' controls at the top right in
// their own strip (never in the bottom bar), nothing on the web. And the
// grid rules that put the sidebar's tile under the buttons.

import { readdirSync, readFileSync } from 'fs'
import { join } from 'path'
import { cleanup, render } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ chrome: { trafficLightSpacer: false, linuxStoplights: false, windowControls: false } }))

vi.mock('@/lib/desktop-chrome', async (orig) => ({ ...(await orig<typeof import('@/lib/desktop-chrome')>()), getDesktopChrome: () => h.chrome }))
vi.mock('@/lib/titlebar-drag', () => ({ titleBarDragOnMouseDown: () => {}, titleBarOnDoubleClick: () => {}, titleBarOnContextMenu: () => {} }))
vi.mock('@/components/TopBar/TrafficLightSpacer', () => ({ default: () => <div data-testid="lights" className="k2-stoplight-spacer" /> }))
vi.mock('@/components/TopBar/LinuxStoplights', () => ({ default: () => <div data-testid="squares" /> }))
vi.mock('@/components/TopBar/WindowControls', () => ({ default: () => <div data-testid="controls" /> }))

import { DesktopSidebarTop, desktopLightsPlace } from './DesktopWindowButtons'

const set = (c: Partial<typeof h.chrome>) => (h.chrome = { trafficLightSpacer: false, linuxStoplights: false, windowControls: false, ...c })

afterEach(() => cleanup())

describe('where the buttons go', () => {
  it('guard: macOS: the lights\' strip, the native buttons\' room in it, a handle for the window', () => {
    set({ trafficLightSpacer: true })
    const { container, getByTestId } = render(<DesktopSidebarTop />)
    const strip = container.querySelector('[data-desktop-sidebar-top]') as HTMLElement
    expect(strip.contains(getByTestId('lights'))).toBe(true)
    expect(strip.hasAttribute('data-stoplight-spacer')).toBe(true)
  })

  it('Linux: the square buttons in the same place', () => {
    set({ linuxStoplights: true })
    const { container, getByTestId } = render(<DesktopSidebarTop />)
    expect(container.querySelector('[data-desktop-sidebar-top]')?.contains(getByTestId('squares'))).toBe(true)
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

  it('guard: macOS and Linux: nothing lifts the sidebar into the buttons\' row; the strip\'s ground reaches their corner', () => {
    // The sidebar keeps the shell's own place under the strip (desktop-mode.css): no rule here moves it up or pads it under the buttons.
    expect(rules.some((r) => /data-lights="sidebar"\]\s*>\s*:first-child/.test(r.sel))).toBe(false)
    expect(css).not.toMatch(/padding-top/)
    expect(rule('[data-desktop-shell] > [data-desktop-sidebar-top]')).toMatch(/z-index:\s*1/)
    const ground = rule('[data-desktop-shell][data-lights="sidebar"] > [data-desktop-sidebar-top]::after')
    expect(ground).toMatch(/width:\s*max\(100%, var\(--dm-lights-corner\)\)/)
    // The corner: the green button's end (the strip's 12px and the spacer, which follows app zoom) and the buttons' own gap; no nudge.
    const shell = rule('[data-desktop-shell]')
    expect(shell).toMatch(/--dm-lights-end:\s*calc\(var\(--k2-stoplight-spacer, 57px\) \+ 12px\)/)
    expect(shell).toMatch(/--dm-lights-corner:\s*calc\(var\(--dm-lights-end\) \+ var\(--dm-lights-gap\)\)/)
    expect(css).not.toMatch(/--dm-lights-dx/)
  })

  it('guard: macOS full screen: the strip goes in every sidebar state; the sidebar and the desktop take its row', () => {
    const fs = '[data-mac-fullscreen] [data-desktop-shell][data-lights="sidebar"]'
    expect(rule(`html${fs} > [data-desktop-sidebar-top]`)).toMatch(/display:\s*none/)
    expect(rule(`html${fs}[data-sidebar-top] > :first-child`)).toMatch(/grid-area:\s*1 \/ 1 \/ 3 \/ 2/)
    expect(rule(`html${fs}[data-sidebar-top] > [data-call-tile-area]`)).toMatch(/grid-area:\s*1 \/ 2 \/ 3 \/ 3/)
    // Beside the slim column, no corner to keep clear.
    expect(rule(`html${fs}[data-sidebar-top][data-rail-pictures] > [data-call-tile-area]`)).toMatch(/margin-left:\s*0/)
    // Windows' strip has no full screen rule: it keeps its place.
    expect(rules.some((r) => /data-mac-fullscreen/.test(r.sel) && /data-lights="strip"/.test(r.sel))).toBe(false)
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
