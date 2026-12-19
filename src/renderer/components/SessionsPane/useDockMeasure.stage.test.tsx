// @vitest-environment jsdom
// The dock measures the chat on screen: never one kept out of sight, and one that comes into its place after the tab.
import { useRef } from 'react'
import { act, cleanup, render, waitFor } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import { measureDock, useDockMeasure, type DockMeasure } from './useDockMeasure'

afterEach(() => {
  cleanup()
  document.body.innerHTML = ''
})

const rect = (left: number, right: number): DOMRect => ({ left, right, top: 0, bottom: 600, width: right - left, height: 600, x: left, y: 0, toJSON: () => ({}) }) as DOMRect

/** A kept chat with its message box from `left` to `right`, as the stage holds it. */
function chat(left: number, right: number, parked: boolean): HTMLElement {
  const el = document.createElement('div')
  el.dataset.retainedChat = 'a'
  el.dataset.tabId = 'chat'
  if (parked) el.setAttribute('data-pinned-chat-parked', '')
  const box = document.createElement('div')
  box.dataset.testid = 'agent-session-thread-compose-box'
  box.getBoundingClientRect = () => rect(left, right)
  el.append(box)
  return el
}

let last: DockMeasure | null = null
function Dock(): React.JSX.Element {
  const ref = useRef<HTMLDivElement | null>(null)
  last = useDockMeasure(ref, 'chat', true)
  return (
    <div>
      <div data-tab-id="chat" />
      <div data-pinned-chat-stage="" />
      <div ref={(el) => { ref.current = el; if (el) el.getBoundingClientRect = () => rect(0, 1000) }} />
    </div>
  )
}

it('a chat out of sight is not measured, 20,000 px away', () => {
  const { container } = render(<Dock />)
  container.querySelector('[data-pinned-chat-stage]')!.append(chat(-19_900, -19_100, true))
  expect(measureDock(container.firstElementChild!.lastElementChild as HTMLElement, 'chat').margin).toBe(0)
})

it('the chat that comes in after its tab, or back into sight, is measured then', async () => {
  const { container } = render(<Dock />)
  expect(last?.margin).toBe(0)
  const stage = container.querySelector('[data-pinned-chat-stage]')!
  const el = chat(100, 900, false)
  await act(async () => { stage.append(el) })
  await waitFor(() => expect(last?.margin).toBe(100))
  await act(async () => { el.setAttribute('data-pinned-chat-parked', '') })
  await waitFor(() => expect(last?.margin).toBe(0))
})

it('an answer being written in a chat is not a reason to look for the chat again', async () => {
  const { container } = render(<Dock />)
  const stage = container.querySelector('[data-pinned-chat-stage]')!
  const el = chat(100, 900, true)
  await act(async () => { stage.append(el) })
  const look = vi.spyOn(container.firstElementChild!, 'querySelector')
  await act(async () => { for (let i = 0; i < 5; i++) el.append(document.createElement('p')) })
  expect(look).not.toHaveBeenCalled()
  // It stands for another tab now (the same agent's chat opened again).
  el.removeAttribute('data-pinned-chat-parked')
  await act(async () => {})
  look.mockClear()
  await act(async () => { el.dataset.tabId = 'other' })
  expect(look).toHaveBeenCalled()
})
