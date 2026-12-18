// Desktop mode snapping: edges give halves, corners quarters, the top the
// whole desktop, nothing in the middle; the snap keys map to the focused
// window's slot (again: its own size), and their defaults clash with no
// other shortcut on either platform.

import { describe, expect, it } from 'vitest'
import { HOTKEYS } from '@shared/hotkeys'
import { DESKTOP_SNAP_KEY_IDS, desktopKeyAction, desktopKeysKeptBy, slotForKey, snapZoneAt } from './snap'

const W = 1200
const H = 800
const key = (k: string, mods: Partial<Record<'ctrlKey' | 'metaKey' | 'altKey' | 'shiftKey', boolean>>) => ({ key: k, code: k, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, ...mods })

describe('desktop snap', () => {
  it('guard: edges, corners and the top', () => {
    expect(snapZoneAt(2, 400, W, H)).toBe('l')
    expect(snapZoneAt(W - 2, 400, W, H)).toBe('r')
    expect(snapZoneAt(600, 2, W, H)).toBe('max')
    expect(snapZoneAt(5, 5, W, H)).toBe('tl')
    expect(snapZoneAt(W - 5, 5, W, H)).toBe('tr')
    expect(snapZoneAt(5, H - 5, W, H)).toBe('bl')
    expect(snapZoneAt(W - 5, H - 5, W, H)).toBe('br')
    expect(snapZoneAt(600, 400, W, H)).toBeNull()
    expect(snapZoneAt(600, H - 2, W, H)).toBeNull()
  })

  it('guard: the keys on macOS and elsewhere', () => {
    expect(desktopKeyAction(key('ArrowLeft', { ctrlKey: true, metaKey: true }), {}, true)).toBe('l')
    expect(desktopKeyAction(key('ArrowRight', { ctrlKey: true, metaKey: true }), {}, true)).toBe('r')
    expect(desktopKeyAction(key('ArrowUp', { ctrlKey: true, metaKey: true }), {}, true)).toBe('max')
    expect(desktopKeyAction(key('ArrowDown', { ctrlKey: true, metaKey: true }), {}, true)).toBe('restore')
    expect(desktopKeyAction(key('ArrowLeft', { metaKey: true }), {}, true)).toBeNull()
    expect(desktopKeyAction(key('ArrowLeft', { ctrlKey: true, altKey: true, shiftKey: true }), {}, false)).toBe('l')
    expect(desktopKeyAction(key('ArrowLeft', { ctrlKey: true, altKey: true }), {}, false)).toBeNull()
  })

  it('the same key again: back to its own size', () => {
    expect(slotForKey('l', undefined)).toBe('l')
    expect(slotForKey('l', 'l')).toBeNull()
    expect(slotForKey('max', 'r')).toBe('max')
  })

  it('guard: the defaults clash with no other shortcut', () => {
    const ids = new Set<string>(Object.values(DESKTOP_SNAP_KEY_IDS))
    for (const mac of [true, false]) {
      const others = HOTKEYS.filter((h) => !ids.has(h.id)).map((h) => (mac ? h.defaultKey : h.defaultKeyOther ?? h.defaultKey)).filter(Boolean)
      for (const id of ids) {
        const h = HOTKEYS.find((x) => x.id === id)!
        expect(others).not.toContain(mac ? h.defaultKey : h.defaultKeyOther)
      }
    }
  })

  it('a dialog keeps the keys', () => {
    const d = { closest: (s: string) => (s.includes('dialog') ? {} : null) } as unknown as EventTarget
    expect(desktopKeysKeptBy(d)).toBe(true)
    expect(desktopKeysKeptBy(null)).toBe(false)
  })
})
