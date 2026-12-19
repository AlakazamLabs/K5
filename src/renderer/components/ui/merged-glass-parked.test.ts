// @vitest-environment jsdom
// The merged glass of a kept chat that is out of sight: its pieces are hidden then, and it must not be taken apart for
// that. What came up meanwhile is seen to as the chat comes back.
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { PARKED_ATTR } from '@/lib/off-window-chat'
import { startMergeLayer, type MergeSpec } from './merged-glass-engine'

const frames = async (n = 3): Promise<void> => {
  for (let i = 0; i < n; i++) await new Promise((r) => requestAnimationFrame(() => r(null)))
}
let stop: () => void
beforeEach(() => vi.stubGlobal('ResizeObserver', class { observe(): void {} disconnect(): void {} }))
afterEach(() => {
  stop()
  vi.unstubAllGlobals()
  document.documentElement.removeAttribute('data-style')
})

it('is left as it is out of sight, and brought up to date on the way back', async () => {
  document.documentElement.setAttribute('data-style', 'terminal')
  const layers = ['glass', 'fill', 'edge', 'sheen', 'shadow'].map((n) => `<i data-k2-merge="${n}"></i>`).join('')
  document.body.innerHTML = `<div data-retained-chat="a"><div id="row"><div id="layer">${layers}<svg data-k2-merge="bar"><path/><path/><path/></svg></div></div></div>`
  const chat = document.querySelector<HTMLElement>('[data-retained-chat]')!
  const row = document.getElementById('row')!
  const measure = vi.fn<MergeSpec['measure']>(() => null)
  stop = startMergeLayer(document.getElementById('layer')!, {
    host: (root) => root.parentElement, measure, glassPieces: () => [], watch: () => [], mutations: { childList: true },
  })
  await frames()
  measure.mockClear()

  chat.setAttribute(PARKED_ATTR, '')
  await frames()
  chat.removeAttribute(PARKED_ATTR)
  await frames()
  // Nothing came up: a switch costs it nothing.
  expect(measure).not.toHaveBeenCalled()

  chat.setAttribute(PARKED_ATTR, '')
  row.append(document.createElement('b'))
  await frames()
  expect(measure).not.toHaveBeenCalled()
  chat.removeAttribute(PARKED_ATTR)
  await frames()
  expect(measure).toHaveBeenCalled()
})
