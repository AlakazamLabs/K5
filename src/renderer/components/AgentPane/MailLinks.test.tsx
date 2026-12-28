// @vitest-environment jsdom
// "Links in this mail": what a person sees, reaches by keyboard, copies and opens.
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'

const m = vi.hoisted(() => ({ openUrl: vi.fn(async (_: string) => {}), copy: vi.fn(async (_: string) => {}) }))
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: m.openUrl }))
vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({ writeText: m.copy }))

import { MailLinks } from './MailLinks'

beforeEach(() => vi.clearAllMocks())
afterEach(cleanup)
const many = (n: number): string => Array.from({ length: n }, (_, i) => `<a href="https://shop.example/${i}">Item ${i}</a>`).join('')

it('nothing below a mail without links', () => {
  const { container } = render(<MailLinks html="<p>Hi</p>" />)
  expect(container.innerHTML).toBe('')
})

it('a link is a button that says it is a link, with its address beside it, and nothing the browser could reach out to', () => {
  const { container } = render(<MailLinks html='<a href="https://shop.example/a?b=c">Shop now</a>' />)
  const link = screen.getByRole('link', { name: 'Shop now' })
  expect([link.tagName, link.getAttribute('type'), (link as HTMLButtonElement).tabIndex]).toEqual(['BUTTON', 'button', 0])
  expect(document.getElementById(link.getAttribute('aria-describedby')!)!.textContent).toBe('https://shop.example/a?b=c')
  expect(screen.getByText('shop.example').tagName).toBe('STRONG')
  expect(container.querySelectorAll('[href], [src], link, iframe').length).toBe(0)
  link.focus()
  expect(document.activeElement).toBe(link)
})

it('opens in the person’s own browser by a click, a click with Ctrl and the middle button, and by nothing less', () => {
  render(<MailLinks html='<a href="https://shop.example/">Shop</a><a href="mailto:ana@mail.example">Ana</a>' />)
  const [shop, ana] = screen.getAllByRole('link')
  fireEvent.mouseOver(shop); fireEvent.mouseDown(shop); fireEvent.mouseUp(document.body); fireEvent(shop, new MouseEvent('auxclick', { bubbles: true, button: 2 }))
  expect(m.openUrl).not.toHaveBeenCalled()
  fireEvent.click(shop); fireEvent.click(shop, { ctrlKey: true }); fireEvent(shop, new MouseEvent('auxclick', { bubbles: true, button: 1 })); fireEvent.click(ana)
  expect(m.openUrl.mock.calls.map((c) => c[0])).toEqual(['https://shop.example/', 'https://shop.example/', 'https://shop.example/', 'mailto:ana@mail.example'])
})

it('copies the address', async () => {
  render(<MailLinks html='<a href="https://shop.example/a">Shop</a>' />)
  fireEvent.click(screen.getByRole('button', { name: 'Copy the address of Shop' }))
  await waitFor(() => expect(m.copy).toHaveBeenCalledWith('https://shop.example/a'))
})

it('a text that names another place gets a hint; what isn’t opened has no button', () => {
  render(<MailLinks html='<a href="https://evil.example/">www.bank.example</a><a href="tel:+15550100">Call</a>' />)
  const [first, second] = screen.getAllByTestId('mail-link')
  expect(within(first).getByTestId('mail-link-names').textContent).toBe('Its text names bank.example, but it leads to evil.example.')
  expect(within(first).getByRole('link').getAttribute('aria-describedby')!.split(' ')).toHaveLength(2)
  expect(within(second).queryAllByRole('button').length + within(second).queryAllByRole('link').length).toBe(0)
  expect(second.textContent).toContain('Not a web or mail address, so it isn’t opened: tel:+15550100')
})

it('shows the first few, then all; another mail starts with its first few', () => {
  const { rerender } = render(<MailLinks html={many(60)} />)
  expect(screen.getAllByRole('link')).toHaveLength(4)
  fireEvent.click(screen.getByRole('button', { name: 'Show all 60' }))
  expect(screen.getAllByRole('link')).toHaveLength(60)
  expect(screen.getByRole('button', { name: 'Show fewer' }).getAttribute('aria-expanded')).toBe('true')
  rerender(<MailLinks html={many(9)} />)
  expect(screen.getAllByRole('link')).toHaveLength(4)
  rerender(<MailLinks html={many(4)} />)
  expect(screen.queryByRole('button', { name: /Show/ })).toBeNull()
})

it('says when one that is not shown yet leads elsewhere than its text says', () => {
  render(<MailLinks html={many(6) + '<a href="https://evil.example/">www.bank.example</a>'} />)
  expect(screen.getByTestId('mail-links-careful').textContent).toBe('One of the others leads elsewhere than its text says.')
  fireEvent.click(screen.getByRole('button', { name: 'Show all 7' }))
  expect(screen.queryByTestId('mail-links-careful')).toBeNull()
  expect(screen.getAllByTestId('mail-link-names')).toHaveLength(1)
})

it('says how many it will show, and keeps two long ones apart', () => {
  const same = 'tel:' + '1'.repeat(200)
  const wrong = vi.spyOn(console, 'error').mockImplementation(() => {})
  render(<MailLinks html={`<a href="${same}2">A</a><a href="${same}3">B</a>` + many(503)} />)
  expect(screen.getAllByTestId('mail-link')).toHaveLength(4)
  expect(wrong).not.toHaveBeenCalled()
  wrong.mockRestore()
  fireEvent.click(screen.getByRole('button', { name: 'Show the first 500' }))
  expect(screen.getAllByTestId('mail-link')).toHaveLength(500)
  expect(screen.getByText('5 more aren’t listed.')).toBeTruthy()
}, 60_000)
