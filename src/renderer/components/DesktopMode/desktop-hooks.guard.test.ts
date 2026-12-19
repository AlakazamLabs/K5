// Desktop mode's hooks into code it shares with Tabs, read from the source
// (TerminalPane has no line to spare, so these are one-line changes):
//   - a terminal marks its session viewed, and takes the keyboard on show,
//     only in the window in front (several windows can be visible at once);
//   - a browser page places itself again after its window moves;
//   - the app window coming back refocuses a terminal only in the window in
//     front (its container's `data-terminal-visible` is `isFrontWindow`).

import { readFileSync } from 'fs'
import { join } from 'path'
import { describe, expect, it } from 'vitest'

const read = (p: string): string => readFileSync(join(__dirname, '..', '..', p), 'utf8')

describe('desktop mode hooks', () => {
  it('guard: viewing and auto-focus wait for the window in front', () => {
    const src = read('kessel-term/TerminalPane.tsx')
    expect(src).toContain('useIsFrontWindow()')
    const viewing = src.indexOf('room.activity.setViewing(agentName, next)')
    const viewingGate = src.lastIndexOf('if (!isTabVisible || !isFrontWindow) return', viewing)
    expect(viewingGate).toBeGreaterThan(-1)
    expect(viewing - viewingGate).toBeLessThan(400)
    const focus = src.indexOf('focusTerminalShadowIfSafe(el, containerRef.current)')
    const focusGate = src.lastIndexOf('if (!isTabVisible || !isFrontWindow) return', focus)
    expect(focusGate).toBeGreaterThan(viewing)
    expect(focus - focusGate).toBeLessThan(300)
  })

  it('guard: a browser page hears that its window moved', () => {
    const src = read('components/BrowserPane/BrowserPane.tsx')
    expect(src).toContain('window.addEventListener(DESKTOP_WINDOW_MOVED, scheduleBoundsPush)')
    expect(src).toContain('window.removeEventListener(DESKTOP_WINDOW_MOVED, scheduleBoundsPush)')
  })

  it('guard: a window past the GPU cap draws its terminals with the DOM painter', () => {
    const src = read('kessel-term/TerminalPane.tsx')
    expect(src).toContain('useDesktopGlSlot()')
    expect(src).toContain("const useWebgl = painterKind === 'webgl' && painterFatal === null && glSlot")
  })

  it('guard: an overlapped window freezes its browser page', () => {
    const src = read('components/BrowserPane/BrowserPane.tsx')
    expect(src).toContain('const overlapped = useDesktopWindowOverlapped()')
    expect(src).toMatch(/const covered = useBrowserCovered\([^\n]*\) \|\| overlapped/)
  })

  it('guard: only the window in front counts as the terminal to focus (no "first terminal in the document")', () => {
    expect(read('kessel-term/TerminalPane.tsx')).toContain('data-terminal-visible={String(isFrontWindow)}')
    expect(read('lib/workspace-switch-focus.ts')).toContain("el.dataset.terminalVisible === 'false'")
    for (const f of ['DesktopWindows.tsx', 'DesktopWindowFrame.tsx', 'DesktopCanvas.tsx']) {
      expect(read(`components/DesktopMode/${f}`)).not.toMatch(/querySelector(All)?\([^)]*(terminal|xterm|shadow)/)
    }
  })

  it('guard: the app window coming back refocuses the terminal only in the window in front', () => {
    const src = read('kessel-term/TerminalPane.tsx')
    const listen = src.indexOf("window.addEventListener('focus', onFocus)")
    const gate = src.lastIndexOf("if (!wasFocused || !tabVisibleRef.current || container.dataset.terminalVisible === 'false') return", listen)
    expect(gate).toBeGreaterThan(-1)
    expect(listen - gate).toBeLessThan(400)
    // The attribute it reads is the window-in-front answer, on the same container.
    expect(src).toMatch(/ref=\{containerRef\}[\s\S]{0,800}data-terminal-visible=\{String\(isFrontWindow\)\}/)
  })
})
