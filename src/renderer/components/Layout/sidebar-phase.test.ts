// The shell's sidebar phase (sidebar-phase.ts): closing shows the collapsed
// form at once; opening keeps it while it slides out, then the open sidebar;
// under reduced motion, open at once.

import { describe, expect, it } from 'vitest'
import { nextSidebarPhase } from './sidebar-phase'

describe('nextSidebarPhase', () => {
  it('guard: closing: the collapsed form at once, from open or while opening', () => {
    expect(nextSidebarPhase('open', true, false)).toBe('collapsed')
    expect(nextSidebarPhase('opening', true, false)).toBe('collapsed')
  })
  it('guard: opening from collapsed slides first (opening); under reduced motion it is open at once', () => {
    expect(nextSidebarPhase('collapsed', false, false)).toBe('opening')
    expect(nextSidebarPhase('collapsed', false, true)).toBe('open')
  })
  it('guard: opening stays opening until pinned; open stays open', () => {
    expect(nextSidebarPhase('opening', false, false)).toBe('opening')
    expect(nextSidebarPhase('open', false, false)).toBe('open')
  })
})
