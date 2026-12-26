// @vitest-environment jsdom
// "Show sidebar" in the bars: only while the rail is hidden and only where no
// input can hover (touch only, `(any-hover: none)`), followed live; there it is
// the shared Button (cut corners in Terminal), named for the keyboard and
// VoiceOver, and a click pins the sidebar open. Elsewhere the edge and its
// handle are the way back, and the bar has no second ».

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render } from '@testing-library/react'

const sidebar = vi.hoisted(() => ({ expand: vi.fn() }))
vi.mock('@/stores/sidebar', () => ({
  useSidebarStore: Object.assign(() => undefined, { getState: () => ({ expand: sidebar.expand }) }),
}))
vi.mock('@/components/Sidebar/SidebarCollapseButton', () => ({
  DoubleChevron: () => <svg data-double-chevron="right" />,
}))

import { NO_HOVER_QUERY, ShowSidebarButton } from './ShowSidebarButton'
import { RailHiddenContext } from './rail-hidden'

/** matchMedia for `(any-hover: none)`, switchable live. */
const media = { noHover: false, listeners: new Set<() => void>() }
beforeEach(() => {
  media.noHover = false
  media.listeners.clear()
  vi.stubGlobal('matchMedia', (q: string) => ({
    get matches() {
      return q === NO_HOVER_QUERY ? media.noHover : false
    },
    media: q,
    addEventListener: (_: string, cb: () => void) => media.listeners.add(cb),
    removeEventListener: (_: string, cb: () => void) => media.listeners.delete(cb),
  }))
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  sidebar.expand.mockReset()
})

function hiddenRail(): ReturnType<typeof render> {
  return render(
    <RailHiddenContext.Provider value={true}>
      <ShowSidebarButton />
    </RailHiddenContext.Provider>,
  )
}

describe('ShowSidebarButton', () => {
  it('guard: touch only, while the rail is hidden: a named, focusable shared Button that pins the sidebar open', () => {
    media.noHover = true
    const r = hiddenRail()
    const button = r.getByRole('button', { name: 'Show sidebar' })
    expect(button.tagName).toBe('BUTTON')
    expect(button.getAttribute('data-k2-chamfer')).toBe('control')
    expect(button.tabIndex).toBe(0)
    fireEvent.click(button)
    expect(sidebar.expand).toHaveBeenCalledTimes(1)
  })

  it('guard: where something can hover (a mouse, a trackpad, a touch laptop with either), none in the bar, rail hidden or not', () => {
    expect(hiddenRail().queryByRole('button')).toBeNull()
    cleanup()
    expect(render(<ShowSidebarButton />).queryByRole('button')).toBeNull()
  })

  it('guard: it follows a change live (a mouse taken away, then plugged in)', () => {
    const r = hiddenRail()
    expect(r.queryByRole('button')).toBeNull()
    act(() => {
      media.noHover = true
      media.listeners.forEach((cb) => cb())
    })
    expect(r.getByRole('button', { name: 'Show sidebar' })).toBeTruthy()
    act(() => {
      media.noHover = false
      media.listeners.forEach((cb) => cb())
    })
    expect(r.queryByRole('button')).toBeNull()
  })

  it('guard: nothing while the rail is drawn or the sidebar is open, touch or not', () => {
    media.noHover = true
    expect(render(<ShowSidebarButton />).queryByRole('button')).toBeNull()
  })
})
