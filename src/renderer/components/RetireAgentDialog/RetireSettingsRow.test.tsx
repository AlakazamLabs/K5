// @vitest-environment jsdom
//
// The retire row in Settings: Retire… and Bring back… for the owner and
// admins; for a Member, only that an agent is retired, nothing for a
// working one.

import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'
import RetireSettingsRow from './RetireSettingsRow'

const working = { id: 'a' }
const retired = { id: 'b', retired: { at: 1_800_000_000_000, note: '', successor: '' } }

afterEach(() => cleanup())

describe('RetireSettingsRow', () => {
  it('gives the owner or an admin Retire and Bring back', () => {
    const { unmount } = render(<RetireSettingsRow project={working} rights={{ supported: true, may: true }} />)
    expect(screen.getByRole('button', { name: 'Retire…' })).toBeTruthy()
    unmount()
    render(<RetireSettingsRow project={retired} rights={{ supported: true, may: true }} />)
    expect(screen.getByRole('button', { name: 'Bring back…' })).toBeTruthy()
  })

  it('shows a Member nothing for a working agent, and only the date for a retired one', () => {
    const { container, unmount } = render(<RetireSettingsRow project={working} rights={{ supported: true, may: false }} />)
    expect(container.textContent).toBe('')
    unmount()
    render(<RetireSettingsRow project={retired} rights={{ supported: true, may: false }} />)
    expect(screen.getByText(/^Retired /)).toBeTruthy()
    expect(screen.queryByRole('button')).toBeNull()
  })

  it('shows nothing on a server without retiring', () => {
    const { container } = render(<RetireSettingsRow project={retired} rights={{ supported: false, may: false }} />)
    expect(container.textContent).toBe('')
  })
})
