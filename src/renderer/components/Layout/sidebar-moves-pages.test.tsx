// @vitest-environment jsdom
//
// The sidebar opening, closing or being dragged wider moves a drawer beside
// it without resizing it, so a Browser page in that drawer must be told to
// place itself again (DESKTOP_WINDOW_MOVED, which every BrowserPane hears),
// or its native frame stays over the sidebar's right edge and the edge can't
// be grabbed on macOS. At most once a frame while dragging, and once more
// when the width has settled.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/daemon-settings', () => ({
  settingsGet: vi.fn(() => new Promise(() => {})),
  settingsUpdate: vi.fn(async () => ({})),
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(() => new Promise(() => {})),
  daemonCliPost: vi.fn(() => new Promise(() => {})),
}))
vi.mock('../TopBar/TopBar', () => ({ default: () => <header data-testid="top-bar" /> }))
vi.mock('@/components/DesktopMode/DesktopSidebarTiles', () => ({
  DesktopSidebarTiles: () => <div data-testid="sidebar-tiles" />,
}))
vi.mock('./AnimatedDrawer', () => ({ default: ({ children, side }: { children: React.ReactNode; side: string }) => <aside data-testid={`drawer-${side}`}>{children}</aside> }))
vi.mock('./sidebar-floor-motion', () => ({ useSidebarFloorMotion: () => {} }))
vi.mock('@/components/Voice/CallPlace', () => ({ RoomCallBand: () => <div data-testid="call-band" /> }))
// Collapsed, the sidebar slides over the page (EdgePeek and PicturesRail
// announce their own moves when it opens and closes): here only the Layout's own are counted.
// Opening to stay, they slide out and then say so (`onPinned`): here at once.
vi.mock('./EdgePeek', async () => {
  const { useEffect } = await import('react')
  return {
    EdgePeek: ({ pin, onPinned }: { pin?: boolean; onPinned?: () => void }) => {
      useEffect(() => void (pin && onPinned?.()), [pin, onPinned])
      return <div data-testid="edge-peek" />
    },
  }
})
vi.mock('./PicturesRail', async () => {
  const { useEffect } = await import('react')
  return {
    PICTURES_RAIL_PX: 61,
    PicturesRail: ({ pin, onPinned }: { pin?: boolean; onPinned?: () => void }) => {
      useEffect(() => void (pin && onPinned?.()), [pin, onPinned])
      return <div data-testid="pictures-rail" />
    },
  }
})

import { act } from 'react'
import { cleanup, fireEvent, render } from '@testing-library/react'
import Layout from './Layout'
import ResizeHandle from '@/components/Sidebar/ResizeHandle'
import { useSidebarStore } from '@/stores/sidebar'
import { resetFirstRunForTests } from '@/stores/first-run'
import { DESKTOP_WINDOW_MOVED } from '@/lib/desktop-mode/window-moved'
import { SIDEBAR_DEFAULT_WIDTH } from '../../../shared/constants'
import { SIDEBAR_SETTLE_EXTRA_MS } from './sidebar-moves-pages'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

let moved = 0
const onMoved = (): void => {
  moved += 1
}

function shell(): React.JSX.Element {
  return (
    <Layout sidebar={<div className="relative h-full"><ResizeHandle /></div>} leftPanel={<div data-testid="files" />}>
      <div data-testid="room" />
    </Layout>
  )
}

/** One frame, then the settle (the slow motion's fallback length and more). */
const frame = (): void => act(() => { vi.advanceTimersByTime(17) })
const settle = (): void => act(() => { vi.advanceTimersByTime(2000 + SIDEBAR_SETTLE_EXTRA_MS) })

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'requestAnimationFrame', 'cancelAnimationFrame'] })
  resetFirstRunForTests()
  useSidebarStore.setState({ isCollapsed: false, width: SIDEBAR_DEFAULT_WIDTH })
  moved = 0
  window.addEventListener(DESKTOP_WINDOW_MOVED, onMoved)
})

afterEach(() => {
  window.removeEventListener(DESKTOP_WINDOW_MOVED, onMoved)
  cleanup()
  vi.useRealTimers()
})

describe('guard: the pages beside the sidebar are placed again when it moves them', () => {
  it('nothing at mount', () => {
    render(shell())
    frame()
    settle()
    expect(moved).toBe(0)
  })

  it('a drag on the edge: once a frame however many moves, and once when it settles', () => {
    render(shell())
    const edge = document.querySelector('[data-resize-edge]') as HTMLElement
    act(() => {
      fireEvent.mouseDown(edge, { clientX: 500 })
      for (let dx = 1; dx <= 12; dx++) fireEvent.mouseMove(document, { clientX: 500 + dx * 5 })
    })
    expect(useSidebarStore.getState().width).toBe(SIDEBAR_DEFAULT_WIDTH + 60)
    expect(moved).toBe(0)
    frame()
    expect(moved).toBe(1)
    act(() => {
      fireEvent.mouseMove(document, { clientX: 580 })
    })
    frame()
    expect(moved).toBe(2)
    act(() => {
      fireEvent.mouseUp(document)
    })
    settle()
    expect(moved).toBe(3)
  })

  it('opening and closing the sidebar', () => {
    render(shell())
    act(() => useSidebarStore.setState({ isCollapsed: true }))
    frame()
    expect(moved).toBe(1)
    settle()
    expect(moved).toBe(2)
    act(() => useSidebarStore.setState({ isCollapsed: false }))
    frame()
    settle()
    expect(moved).toBe(4)
  })
})
