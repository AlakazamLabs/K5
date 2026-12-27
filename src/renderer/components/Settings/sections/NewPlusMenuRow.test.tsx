// @vitest-environment jsdom
// Settings → General → Troubleshooting → "New + menu": on when nothing was
// chosen, kept on this computer, and what the + reads at its next click.

import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { NEW_PLUS_MENU_KEY, newPlusMenuOn } from '@/components/PlusMenu/old-plus-list'
import { NewPlusMenuRow } from './NewPlusMenuRow'

const toggle = (): HTMLElement => screen.getByRole('switch', { name: 'New + menu' })

describe('the New + menu row', () => {
  beforeEach(() => window.localStorage.clear())
  afterEach(() => cleanup())

  it('guard: on by default; off is kept and read by the +; on again leaves nothing behind', () => {
    render(<NewPlusMenuRow />)
    expect(screen.getByText('Agents, apps and new files side by side, with search. Off: the list as before.')).toBeTruthy()
    expect([toggle().getAttribute('aria-checked'), newPlusMenuOn()]).toEqual(['true', true])
    fireEvent.click(toggle())
    expect([toggle().getAttribute('aria-checked'), newPlusMenuOn(), window.localStorage.getItem(NEW_PLUS_MENU_KEY)]).toEqual(['false', false, '0'])
    fireEvent.click(toggle())
    expect([newPlusMenuOn(), window.localStorage.getItem(NEW_PLUS_MENU_KEY)]).toEqual([true, null])
  })
})
