// @vitest-environment jsdom
// "Show sidebar": the one visible way back while the rail is hidden, on every
// system and in the browser: the shared Button (cut corners in Terminal),
// named for the keyboard and VoiceOver; a click pins the sidebar open.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render } from '@testing-library/react'

const sidebar = vi.hoisted(() => ({ expand: vi.fn() }))
vi.mock('@/stores/sidebar', () => ({
  useSidebarStore: Object.assign(() => undefined, { getState: () => ({ expand: sidebar.expand }) }),
}))
vi.mock('@/components/Sidebar/SidebarCollapseButton', () => ({
  DoubleChevron: () => <svg data-double-chevron="right" />,
}))

import { ShowSidebarButton } from './ShowSidebarButton'
import { RailHiddenContext } from './rail-hidden'

afterEach(() => {
  cleanup()
  sidebar.expand.mockReset()
})

describe('ShowSidebarButton', () => {
  it('guard: while the rail is hidden: a named, focusable shared Button that pins the sidebar open', () => {
    const r = render(
      <RailHiddenContext.Provider value={true}>
        <ShowSidebarButton />
      </RailHiddenContext.Provider>,
    )
    const button = r.getByRole('button', { name: 'Show sidebar' })
    expect(button.tagName).toBe('BUTTON')
    expect(button.getAttribute('data-k2-chamfer')).toBe('control')
    expect(button.tabIndex).toBe(0)
    fireEvent.click(button)
    expect(sidebar.expand).toHaveBeenCalledTimes(1)
  })

  it('guard: nothing while the rail is drawn or the sidebar is open', () => {
    const r = render(<ShowSidebarButton />)
    expect(r.queryByRole('button')).toBeNull()
  })
})
