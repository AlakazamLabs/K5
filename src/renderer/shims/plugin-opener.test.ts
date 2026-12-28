// @vitest-environment jsdom
import { afterEach, expect, it, vi } from 'vitest'
import { openUrl } from './plugin-opener'

afterEach(() => vi.restoreAllMocks())

it('a web address opens in a tab of its own, which isn’t told where it came from', async () => {
  const open = vi.spyOn(window, 'open').mockReturnValue(null)
  await openUrl('https://shop.example/')
  expect(open.mock.calls).toEqual([['https://shop.example/', '_blank', 'noopener,noreferrer']])
})

it('a mail address goes to the person’s mail program; other kinds go nowhere', async () => {
  const open = vi.spyOn(window, 'open').mockReturnValue(null)
  const warn = vi.spyOn(console, 'warn').mockImplementation(() => {})
  const assign = vi.fn()
  vi.stubGlobal('window', { open, location: { assign } })
  await openUrl('mailto:ana@mail.example')
  expect(assign).toHaveBeenCalledWith('mailto:ana@mail.example')
  await openUrl('javascript:1')
  expect([assign.mock.calls.length, open.mock.calls.length, warn.mock.calls.length]).toEqual([1, 0, 1])
  vi.unstubAllGlobals()
})
