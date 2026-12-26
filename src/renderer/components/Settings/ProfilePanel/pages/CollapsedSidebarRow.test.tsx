// @vitest-environment jsdom
import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, fireEvent, render } from '@testing-library/react'
import CollapsedSidebarRow from './CollapsedSidebarRow'
import { useCollapsedStyleStore } from '@/components/Layout/collapsed-style'

afterEach(() => {
  cleanup()
  localStorage.clear()
  useCollapsedStyleStore.setState({ style: 'pictures' })
})

describe('Sidebar page: when the sidebar is collapsed', () => {
  it('guard: two choices, each with its line; Pictures by default; a pick is kept on this computer', () => {
    const r = render(<CollapsedSidebarRow />)
    expect(r.getByRole('radiogroup', { name: 'When the sidebar is collapsed' })).toBeTruthy()
    const pictures = r.getByRole('radio', { name: 'Pictures' }) as HTMLInputElement
    const hidden = r.getByRole('radio', { name: 'Hidden' }) as HTMLInputElement
    expect([pictures.checked, hidden.checked]).toEqual([true, false])
    const says = (el: HTMLElement): string | null => document.getElementById(el.getAttribute('aria-describedby')!)!.textContent
    expect(says(pictures)).toBe("Your agents' pictures stay at the side. Hover over them to see the whole sidebar.")
    expect(says(hidden)).toBe("Nothing stays at the side. Hover at the window's left edge to see it.")
    expect(r.getByText('On this computer.')).toBeTruthy()
    fireEvent.click(hidden)
    expect(useCollapsedStyleStore.getState().style).toBe('hidden')
    expect(localStorage.getItem('k2.collapsedSidebar.v1')).toBe('hidden')
    expect([pictures.checked, hidden.checked]).toEqual([false, true])
  })
})
