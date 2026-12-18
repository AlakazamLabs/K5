// Desktop mode's traffic-light source: on while a desktop's sidebar strip is
// drawn (counted), Zen still wins, the Style's place moves only by the
// nudge, and the CSS makes the same room the native lights move by.

import { readFileSync } from 'fs'
import { join } from 'path'
import { describe, expect, it, vi } from 'vitest'
import { desktopLightsNudge, desktopLightsOn, onDesktopLightsChange, setDesktopLights } from './desktop-lights'
import { trafficLightCommand, trafficLightOffsets } from '@/lib/traffic-lights'

describe('the source', () => {
  it('is on while any strip is drawn, and says so once per change', () => {
    const fn = vi.fn()
    const off = onDesktopLightsChange(fn)
    setDesktopLights(true)
    setDesktopLights(true)
    expect(desktopLightsOn()).toBe(true)
    setDesktopLights(false)
    expect(desktopLightsOn()).toBe(true)
    setDesktopLights(false)
    expect(desktopLightsOn()).toBe(false)
    setDesktopLights(false)
    expect(desktopLightsOn()).toBe(false)
    expect(fn).toHaveBeenCalledTimes(2)
    off()
  })
})

describe('the lights\' place', () => {
  it('guard: in Glass they move in from the tile\'s corner; Terminal keeps the top bar\'s place; off is today\'s', () => {
    for (const styleId of ['glass', 'terminal']) {
      const base = trafficLightCommand({ styleId, inset: 10 })
      const desk = trafficLightCommand({ styleId, inset: 10, desktop: true })
      const n = desktopLightsNudge(styleId)
      expect(desk.x).toBe(base.x + n.x)
      expect(desk.y).toBe(base.y + n.y)
      expect(trafficLightCommand({ styleId, inset: 10, desktop: false })).toEqual(base)
    }
    expect(desktopLightsNudge('terminal')).toEqual({ x: 0, y: 0 })
    expect(trafficLightOffsets(10).x).toBe(10)
  })

  it('guard: Zen still wins over the desktop', () => {
    const zen = { square: false, x: 4, y: 4 }
    expect(trafficLightCommand({ styleId: 'glass', inset: 10, zen, desktop: true })).toEqual(trafficLightCommand({ styleId: 'glass', inset: 10, zen }))
  })

  it('guard: the strip\'s CSS makes the same room (--dm-lights-dx) per Style', () => {
    const css = readFileSync(join(__dirname, '../../components/DesktopMode/desktop-lights.css'), 'utf8')
    const glass = /html\[data-style="glass"\][^{]*\{[^}]*--dm-lights-dx:\s*(\d+)px/.exec(css)
    expect(Number(glass?.[1])).toBe(desktopLightsNudge('glass').x)
    expect(/\[data-desktop-shell\]\s*\{[^}]*--dm-lights-dx:\s*0px/.test(css)).toBe(true)
  })
})
