// @vitest-environment jsdom
// Settings → General's third-party notices: the row opens a read-only panel
// with the daemon's text as plain preformatted text, never markup.

import React from 'react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'

const notices = vi.hoisted(() => ({ fetch: vi.fn<() => Promise<string>>() }))
vi.mock('@/lib/third-party-notices', () => ({ fetchThirdPartyNotices: notices.fetch }))

import { ThirdPartyNoticesRow } from './ThirdPartyNoticesRow'
import { GENERAL_MANIFEST } from './GeneralSection'

afterEach(() => {
  cleanup()
  notices.fetch.mockReset()
})

describe('ThirdPartyNoticesRow', () => {
  it('shows the row with its search id and fetches nothing until opened', () => {
    const { container } = render(<ThirdPartyNoticesRow />)
    expect(screen.getByText('Third-party notices')).toBeTruthy()
    expect(container.querySelector('[data-settings-id="general.third-party-notices"]')).toBeTruthy()
    expect(notices.fetch).not.toHaveBeenCalled()
  })

  it('opens the text in a <pre>, markup shown literally, and Escape closes it', async () => {
    const text = 'serde 1.0.0 | MIT\n<b>x</b> <script>alert(1)</script>\n'
    notices.fetch.mockResolvedValue(text)
    render(<ThirdPartyNoticesRow />)
    fireEvent.click(screen.getByRole('button', { name: 'View' }))
    const pre = await screen.findByTestId('third-party-notices-text')
    expect(pre.tagName).toBe('PRE')
    expect(pre.textContent).toBe(text)
    const dialog = screen.getByTestId('third-party-notices-dialog')
    expect(dialog.querySelector('b')).toBeNull()
    expect(dialog.querySelector('script')).toBeNull()
    expect(notices.fetch).toHaveBeenCalledTimes(1)
    fireEvent.keyDown(document.body, { key: 'Escape' })
    await waitFor(() => expect(screen.queryByTestId('third-party-notices-dialog')).toBeNull())
  })

  it('shows the whole one notices file, about 3.5 MB, byte for byte', async () => {
    // The combined list (THIRD-PARTY-NOTICES.txt) is about 3.4 MB: the row
    // shows all of it, untruncated, in one <pre>.
    const line = 'crate 1.0.0  MIT OR Apache-2.0  https://crates.io/crates/crate/1.0.0\n'
    const text = 'THIRD-PARTY NOTICES\n' + line.repeat(Math.ceil(3_500_000 / line.length)) + 'END OF THIRD-PARTY NOTICES\n'
    notices.fetch.mockResolvedValue(text)
    render(<ThirdPartyNoticesRow />)
    fireEvent.click(screen.getByRole('button', { name: 'View' }))
    const pre = await screen.findByTestId('third-party-notices-text')
    expect(text.length).toBeGreaterThan(3_500_000)
    expect(pre.textContent?.length).toBe(text.length)
    expect(pre.textContent).toBe(text)
  })

  it('says why when the daemon cannot answer', async () => {
    notices.fetch.mockRejectedValue(new Error('daemon unreachable'))
    render(<ThirdPartyNoticesRow />)
    fireEvent.click(screen.getByRole('button', { name: 'View' }))
    const err = await screen.findByTestId('third-party-notices-error')
    expect(err.textContent).toContain('daemon unreachable')
    expect(screen.queryByTestId('third-party-notices-text')).toBeNull()
  })

  it('has a search entry that finds it by licence words', () => {
    const entry = GENERAL_MANIFEST.find((e) => e.id === 'general.third-party-notices')
    expect(entry?.label).toBe('Third-party notices')
    for (const k of ['licence', 'license', 'notices', 'open source', 'attribution']) expect(entry?.keywords).toContain(k)
  })
})
