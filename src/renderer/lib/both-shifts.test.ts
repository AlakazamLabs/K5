// @vitest-environment jsdom
import { describe, it, expect, vi } from 'vitest'
import { BOTH_SHIFTS_MS, BothShiftsDetector, installBothShifts } from './both-shifts'

describe('both Shift keys together', () => {
  it('fires when the second Shift goes down while the first is held', () => {
    const d = new BothShiftsDetector()
    expect(d.down('ShiftLeft')).toBe(false)
    expect(d.down('ShiftRight')).toBe(true)
  })

  it('fires in either order, and once per press', () => {
    const d = new BothShiftsDetector()
    expect(d.down('ShiftRight')).toBe(false)
    expect(d.down('ShiftLeft')).toBe(true)
    // Releasing one and pressing it again while the other is still held is the same press.
    d.up('ShiftLeft')
    expect(d.down('ShiftLeft')).toBe(false)
    d.up('ShiftLeft')
    d.up('ShiftRight')
    expect(d.down('ShiftLeft')).toBe(false)
    expect(d.down('ShiftRight')).toBe(true)
  })

  it('never fires for Shift+typing, one Shift, or key repeat', () => {
    const d = new BothShiftsDetector()
    expect(d.down('ShiftLeft')).toBe(false)
    expect(d.down('KeyA')).toBe(false)
    expect(d.down('ShiftRight')).toBe(false)
    d.up('ShiftLeft')
    d.up('ShiftRight')
    expect(d.down('ShiftLeft')).toBe(false)
    expect(d.down('ShiftLeft', { repeat: true })).toBe(false)
    d.up('ShiftLeft')
    expect(d.down('ShiftRight')).toBe(false)
  })

  it('forgets held keys when the window loses focus', () => {
    const d = new BothShiftsDetector()
    expect(d.down('ShiftLeft')).toBe(false)
    d.reset()
    expect(d.down('ShiftRight')).toBe(false)
  })

  it('is quiet after a system shortcut that swallows the Shift release (a screenshot, Cmd+Shift+4)', () => {
    vi.useFakeTimers()
    const onChord = vi.fn()
    const stop = installBothShifts(onChord)
    try {
      const key = (type: string, code: string, metaKey = false): void => {
        window.dispatchEvent(new KeyboardEvent(type, { code, metaKey, shiftKey: code.startsWith('Shift') }))
      }
      // The page sees Cmd and Shift go down; the system takes the 4 and
      // the releases.
      key('keydown', 'MetaLeft', true)
      key('keydown', 'ShiftLeft', true)
      // Straight on, or after the drop: a capital letter with the other Shift.
      vi.advanceTimersByTime(100)
      key('keydown', 'ShiftRight')
      expect(onChord).not.toHaveBeenCalled()
      key('keyup', 'ShiftRight')
      vi.advanceTimersByTime(5000)
      key('keydown', 'ShiftRight')
      expect(onChord).not.toHaveBeenCalled()
      key('keyup', 'ShiftRight')
      // The real chord still opens it, at the first try.
      vi.advanceTimersByTime(5000)
      key('keydown', 'ShiftLeft')
      vi.advanceTimersByTime(80)
      key('keydown', 'ShiftRight')
      expect(onChord).toHaveBeenCalledTimes(1)
    } finally {
      stop()
      vi.useRealTimers()
    }
  })

  /** The keys as the window sees them, `wait` ms before each. */
  function chords(...keys: Array<[wait: number, type: string, code: string, init?: KeyboardEventInit]>): number {
    vi.useFakeTimers()
    const onChord = vi.fn()
    const stop = installBothShifts(onChord)
    try {
      for (const [wait, type, code, init] of keys) {
        vi.advanceTimersByTime(wait)
        window.dispatchEvent(new KeyboardEvent(type, { code, ...init }))
      }
      return onChord.mock.calls.length
    } finally {
      stop()
      vi.useRealTimers()
    }
  }

  it('a Shift whose release never came is no half of a later press', () => {
    expect(chords([0, 'keydown', 'ShiftLeft'], [BOTH_SHIFTS_MS + 1, 'keydown', 'ShiftRight'])).toBe(0)
    expect(chords([0, 'keydown', 'ShiftLeft'], [BOTH_SHIFTS_MS, 'keydown', 'ShiftRight'])).toBe(1)
  })

  it('a press with Cmd, Ctrl or Alt held is another shortcut', () => {
    for (const init of [{ metaKey: true }, { ctrlKey: true }, { altKey: true }]) {
      expect(chords([0, 'keydown', 'ShiftLeft', init], [50, 'keydown', 'ShiftRight'])).toBe(0)
      expect(chords([0, 'keydown', 'ShiftLeft'], [50, 'keydown', 'ShiftRight', init])).toBe(0)
    }
  })

  it('a release that leaves no Shift down forgets both', () => {
    // WebKit reports releasing one Shift while the other is down as a keydown.
    expect(
      chords(
        [0, 'keydown', 'ShiftLeft', { shiftKey: true }],
        [50, 'keydown', 'KeyA', { shiftKey: true }],
        [50, 'keydown', 'ShiftRight', { shiftKey: true }],
        [BOTH_SHIFTS_MS + 1, 'keydown', 'ShiftLeft', { shiftKey: true }],
        [50, 'keyup', 'ShiftRight', { shiftKey: false }],
        [50, 'keydown', 'ShiftRight', { shiftKey: true }],
      ),
    ).toBe(0)
  })

  it('listens on the window in the capture phase and cleans up', () => {
    const onChord = vi.fn()
    const stop = installBothShifts(onChord)
    window.dispatchEvent(new KeyboardEvent('keydown', { code: 'ShiftLeft' }))
    window.dispatchEvent(new KeyboardEvent('keydown', { code: 'ShiftRight' }))
    expect(onChord).toHaveBeenCalledTimes(1)
    window.dispatchEvent(new KeyboardEvent('keyup', { code: 'ShiftLeft' }))
    window.dispatchEvent(new KeyboardEvent('keyup', { code: 'ShiftRight' }))
    stop()
    window.dispatchEvent(new KeyboardEvent('keydown', { code: 'ShiftLeft' }))
    window.dispatchEvent(new KeyboardEvent('keydown', { code: 'ShiftRight' }))
    expect(onChord).toHaveBeenCalledTimes(1)
  })
})
