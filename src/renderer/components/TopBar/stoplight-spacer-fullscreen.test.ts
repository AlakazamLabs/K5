// The bars' room for macOS's window buttons, in full screen: no width, and
// the gap after it taken back, so every bar's first item is at the bar's own
// start padding; gliding there with the shared fast timing, at once with
// Reduce Motion. The spacer stays in the bar, so a Glass bar keeps its start
// padding (its "no spacer" rule never matches it).

import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'
import { TRAFFIC_LIGHT_CLUSTER_GAP_PX } from '@/lib/desktop-chrome'

const here = dirname(fileURLToPath(import.meta.url))
const globals = readFileSync(join(here, '../../globals.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
const body = (sel: string): string => {
  const at = globals.indexOf(`${sel} {`)
  expect(at, sel).toBeGreaterThan(-1)
  return globals.slice(at, globals.indexOf('}', at))
}

describe('the buttons\' room in macOS full screen', () => {
  it('guard: the bars\' spacer and the brief windows\' take no room, and the gap after each is taken back', () => {
    expect(body('html[data-mac-fullscreen] .k2-stoplight-spacer')).toMatch(/width:\s*0;[\s\S]*margin-right:\s*-14px/)
    expect(TRAFFIC_LIGHT_CLUSTER_GAP_PX).toBe(14)
    expect(body('html[data-mac-fullscreen] .k2-stoplight-spacer-brief')).toMatch(/width:\s*0;[\s\S]*margin-right:\s*-12px/)
  })

  it('guard: they glide with the shared fast timing, and go at once with Reduce Motion', () => {
    expect(globals).toMatch(/\.k2-stoplight-spacer,\s*\.k2-stoplight-spacer-brief\s*\{\s*transition:\s*width var\(--motion-duration-fast\) var\(--motion-ease-standard\),\s*margin var\(--motion-duration-fast\) var\(--motion-ease-standard\);/)
    expect(globals).toMatch(/@media \(prefers-reduced-motion: reduce\)\s*\{\s*\.k2-stoplight-spacer,\s*\.k2-stoplight-spacer-brief\s*\{\s*transition:\s*none;\s*\}/)
  })

  it('guard: every bar\'s spacer starts the full screen watch (the same element everywhere), and the brief and ticket windows start it too', () => {
    const read = (rel: string): string => readFileSync(join(here, rel), 'utf8')
    expect(read('TrafficLightSpacer.tsx')).toContain('useEffect(() => startMacFullscreenWatch(), [])')
    expect(read('../Feedback/BriefFrame.tsx')).toContain('startMacFullscreenWatch()')
    expect(read('../Feedback/TicketWindow.tsx')).toContain('startMacFullscreenWatch()')
    expect(read('../DesktopMode/DesktopWindowButtons.tsx')).toContain('startMacFullscreenWatch()')
  })
})
