// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, renderHook } from '@testing-library/react'
import { COLLAPSED_STYLE_STORAGE_KEY, PICTURES_MIN_WINDOW_PX, collapsedHidesSidebar, collapsedStyleFor, parseCollapsedStyle, useCollapsedStyle, useCollapsedStyleStore } from './collapsed-style'

function width(px: number): void {
  Object.defineProperty(window, 'innerWidth', { configurable: true, value: px })
  window.dispatchEvent(new Event('resize'))
}

afterEach(() => {
  cleanup()
  localStorage.clear()
  useCollapsedStyleStore.setState({ style: 'pictures' })
  width(1024)
})

describe("the collapsed sidebar's style", () => {
  it('guard: pictures by default; only the stored word "hidden" hides it, any other value means pictures', async () => {
    expect(useCollapsedStyleStore.getState().style).toBe('pictures')
    for (const v of [null, undefined, '', 'icons', 'Hidden', 1, {}]) expect(parseCollapsedStyle(v), String(v)).toBe('pictures')
    expect(parseCollapsedStyle('hidden')).toBe('hidden')
    expect(collapsedHidesSidebar('hidden')).toBe(true)
    expect(collapsedHidesSidebar('pictures')).toBe(false)
  })

  it('guard: the choice is kept on this computer and read back at start', async () => {
    useCollapsedStyleStore.getState().setStyle('hidden')
    expect(localStorage.getItem(COLLAPSED_STYLE_STORAGE_KEY)).toBe('hidden')
    vi.resetModules()
    const again = await import('./collapsed-style')
    expect(again.useCollapsedStyleStore.getState().style).toBe('hidden')
    again.useCollapsedStyleStore.getState().setStyle('pictures')
    expect(localStorage.getItem(COLLAPSED_STYLE_STORAGE_KEY)).toBe('pictures')
  })

  it('guard: another window on this computer changing it changes this one', () => {
    const { result } = renderHook(() => useCollapsedStyle())
    expect(result.current).toBe('pictures')
    localStorage.setItem(COLLAPSED_STYLE_STORAGE_KEY, 'hidden')
    act(() => void window.dispatchEvent(new StorageEvent('storage', { key: COLLAPSED_STYLE_STORAGE_KEY })))
    expect(result.current).toBe('hidden')
  })

  it('guard: a narrow window acts as hidden and keeps the choice', () => {
    expect(collapsedStyleFor('pictures', PICTURES_MIN_WINDOW_PX - 1)).toBe('hidden')
    expect(collapsedStyleFor('pictures', PICTURES_MIN_WINDOW_PX)).toBe('pictures')
    expect(collapsedStyleFor('hidden', 2000)).toBe('hidden')
    const { result } = renderHook(() => useCollapsedStyle())
    act(() => width(500))
    expect(result.current).toBe('hidden')
    expect(useCollapsedStyleStore.getState().style).toBe('pictures')
    act(() => width(1200))
    expect(result.current).toBe('pictures')
  })
})
