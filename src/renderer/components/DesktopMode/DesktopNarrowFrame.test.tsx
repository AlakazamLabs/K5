// @vitest-environment jsdom
//
// Desktop mode's narrow fallback: below two windows side by side the desktop
// shows its windows as tabs, and goes back when there is room, with a little
// give at the line. Crossing it either way never remounts the window layer.
// The strip lists every tab (and open drawer apps), marks the focused one,
// and a pick brings that window up.

import { act, cleanup, fireEvent, render } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { useEffect } from 'react'

const h = vi.hoisted(() => ({ ro: [] as Array<(w: number) => void>, showWindow: vi.fn() }))

vi.mock('@/components/Room/RoomContext', () => {
  const term = (id: string, title: string) => ({ id, title, isSystemAgent: false, mosaicTree: null, paneGroups: new Map([['g', { items: [{ type: 'terminal', data: {} }], activeItemIndex: 0 }]]) })
  const s = { tabs: [term('t-1', 'build'), term('t-2', 'tests')], extraGroups: [], activeTabId: 't-2', activeGroupIndex: 0, activeWorkspaceKey: 'p-website:w-1' }
  return { useRoom: () => ({ scope: { id: 'primary' } }), useRoomTabs: (sel: (x: typeof s) => unknown) => sel(s) }
})
vi.mock('@/lib/desktop-mode/dock-actions', async () => {
  const actual = await vi.importActual<typeof import('@/lib/desktop-mode/dock-actions')>('@/lib/desktop-mode/dock-actions')
  return { ...actual, desktopDockActions: () => ({ ...actual.defaultDockActions, showWindow: h.showWindow }) }
})

import { DesktopNarrowFrame, useDesktopNarrow } from './DesktopNarrowFrame'
import { DESKTOP_NARROW_GIVE_PX, DESKTOP_NARROW_PX, narrowWindowStyle, nextDesktopNarrow } from '@/lib/desktop-mode/narrow'
import { desktopKey, memoryDesktopBackend, setDesktopBackend, useDesktopModeStore } from '@/stores/desktop-mode'
import { useDesktopStackingStore } from '@/stores/desktop-stacking'

class FakeResizeObserver {
  constructor(private cb: ResizeObserverCallback) {
    h.ro.push((w) => this.cb([{ contentRect: { width: w } } as ResizeObserverEntry], this as unknown as ResizeObserver))
  }
  observe(): void {}
  disconnect(): void {}
  unobserve(): void {}
}

let mounts = 0
function WindowLayer(): React.JSX.Element {
  const narrow = useDesktopNarrow()
  useEffect(() => {
    mounts += 1
  }, [])
  return <div data-testid="layer" data-narrow={narrow ? 'yes' : 'no'} />
}

const resize = (w: number) => act(() => h.ro.forEach((fn) => fn(w)))

beforeEach(() => {
  h.ro = []
  h.showWindow = vi.fn()
  mounts = 0
  vi.stubGlobal('ResizeObserver', FakeResizeObserver)
  useDesktopModeStore.setState({ desktops: {} })
  useDesktopStackingStore.setState({ stacks: {} })
  setDesktopBackend(memoryDesktopBackend())
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

describe('the line', () => {
  it('two windows side by side, with a little give on the way back', () => {
    expect(DESKTOP_NARROW_PX).toBe(750)
    expect(nextDesktopNarrow(false, 749)).toBe(true)
    expect(nextDesktopNarrow(false, 750)).toBe(false)
    expect(nextDesktopNarrow(true, 750 + DESKTOP_NARROW_GIVE_PX - 1)).toBe(true)
    expect(nextDesktopNarrow(true, 750 + DESKTOP_NARROW_GIVE_PX)).toBe(false)
    // Not drawn yet (0 wide): keep the last answer.
    expect(nextDesktopNarrow(true, 0)).toBe(true)
  })

  it('guard: narrow, the focused window fills the area and the rest are hidden, by style only', () => {
    expect(narrowWindowStyle(false, 'a', 'a')).toBeNull()
    expect(narrowWindowStyle(true, 'a', 'a')).toMatchObject({ left: 0, top: 0, width: '100%', height: '100%' })
    expect(narrowWindowStyle(true, 'b', 'a')).toEqual({ display: 'none' })
  })
})

describe('the frame', () => {
  it('guard: crossing the line both ways shows and hides the strip and never remounts the window layer', () => {
    const { container, getByTestId } = render(
      <DesktopNarrowFrame>
        <WindowLayer />
      </DesktopNarrowFrame>,
    )
    const strip = () => container.querySelector('[data-desktop-tab-strip]')
    resize(1200)
    expect(strip()).toBeNull()
    resize(600)
    expect(strip()).toBeTruthy()
    expect(getByTestId('layer').getAttribute('data-narrow')).toBe('yes')
    resize(1200)
    expect(strip()).toBeNull()
    resize(600)
    resize(1200)
    expect(getByTestId('layer').getAttribute('data-narrow')).toBe('no')
    expect(mounts).toBe(1)
  })

  it('the strip lists every tab and the open drawer apps, marks the focused one, and a pick brings it up', async () => {
    await useDesktopModeStore.getState().apply(desktopKey('primary', 'p-website:w-1'), [{ op: 'place', id: 'app:files', r: [0, 0, 0.5, 0.5] }])
    const { container } = render(
      <DesktopNarrowFrame>
        <WindowLayer />
      </DesktopNarrowFrame>,
    )
    resize(600)
    const tabs = Array.from(container.querySelectorAll('[role="tab"]'))
    expect(tabs.map((t) => t.textContent)).toEqual(['build', 'tests', 'Files'])
    expect(tabs[1].getAttribute('aria-selected')).toBe('true')
    fireEvent.click(tabs[0])
    expect(h.showWindow).toHaveBeenCalledWith({ room: { scope: { id: 'primary' } }, key: 'primary|p-website:w-1' }, 't-1')
  })
})

describe('the frame, focus and zoom', () => {
  it('guard: a focused drawer app is the strip\'s selected tab', async () => {
    const key = desktopKey('primary', 'p-website:w-1')
    await useDesktopModeStore.getState().apply(key, [{ op: 'place', id: 'app:files', r: [0, 0, 0.5, 0.5] }])
    useDesktopStackingStore.setState({ stacks: { [key]: { order: ['t-2', 'app:files'], focused: 'app:files' } } })
    const { container } = render(
      <DesktopNarrowFrame>
        <WindowLayer />
      </DesktopNarrowFrame>,
    )
    resize(600)
    const selected = Array.from(container.querySelectorAll('[role="tab"][aria-selected="true"]')).map((t) => t.textContent)
    expect(selected).toEqual(['Files'])
  })

  it('guard: on mount it measures in CSS px (as the observer does), so under App Zoom it starts on the right side of the line', () => {
    Object.defineProperty(HTMLElement.prototype, 'clientWidth', { configurable: true, get: () => 600 })
    try {
      const { container } = render(
        <DesktopNarrowFrame>
          <WindowLayer />
        </DesktopNarrowFrame>,
      )
      expect(container.querySelector('[data-desktop-tab-strip]')).toBeTruthy()
    } finally {
      delete (HTMLElement.prototype as unknown as { clientWidth?: number }).clientWidth
    }
  })
})
