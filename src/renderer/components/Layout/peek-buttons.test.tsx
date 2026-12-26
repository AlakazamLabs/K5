// @vitest-environment jsdom
//
// The Hidden sidebar and the window's buttons (macOS, Desktop mode): drawn,
// it shows the buttons and marks its slot; the pointer on or by the buttons'
// rectangle holds it open (the pointer leaves the page onto the native
// buttons with no event after it); a pointer event from anywhere else lets go.

import { cleanup, render } from '@testing-library/react'
import { useRef } from 'react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { HOLD_BUTTONS, usePeekButtons } from './peek-buttons'
import { __resetWindowButtonsForTests, windowButtonFacts } from '@/lib/desktop-mode/window-buttons'
import type { EdgePeekController } from './edge-peek'

afterEach(() => {
  cleanup()
  __resetWindowButtonsForTests()
  vi.restoreAllMocks()
})

function setup(away: boolean, mounted = true) {
  const holds: boolean[] = []
  const ctl = { hold: (key: string, on: boolean) => key === HOLD_BUTTONS && holds.push(on) } as unknown as EdgePeekController
  // The strip's bottom, window px (38 at 100%).
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    const b = this.hasAttribute('data-desktop-sidebar-top') ? 38 : 0
    return { x: 0, y: 0, left: 0, top: 0, right: 0, bottom: b, width: 0, height: b, toJSON: () => ({}) } as DOMRect
  })
  function Peek({ on }: { on: boolean }): React.JSX.Element {
    const zone = useRef<HTMLDivElement>(null)
    usePeekButtons(ctl, zone, on)
    return (
      <div data-desktop-shell="" data-lights-away={away ? '' : undefined}>
        <div data-edge-peek="" data-testid="slot">
          <div ref={zone} data-edge-peek-zone="" />
        </div>
        <div data-desktop-sidebar-top="" />
      </div>
    )
  }
  const r = render(<Peek on={mounted} />)
  return { r, holds, Peek }
}
const move = (x: number, y: number): void => {
  window.dispatchEvent(new MouseEvent('pointermove', { clientX: x, clientY: y }))
}

describe('the Hidden sidebar and the window\'s buttons', () => {
  it('guard: drawn: the buttons show and the slot says it is drawn; gone: neither', () => {
    const { r, Peek } = setup(true)
    expect(windowButtonFacts().peekShown).toBe(true)
    expect(r.getByTestId('slot').hasAttribute('data-peek-drawn')).toBe(true)
    r.rerender(<Peek on={false} />)
    expect(windowButtonFacts().peekShown).toBe(false)
    expect(r.getByTestId('slot').hasAttribute('data-peek-drawn')).toBe(false)
  })

  it('guard: the pointer on the green button or bordering the cluster holds it open; a move anywhere else lets go', () => {
    const { holds } = setup(true)
    move(62, 19)
    expect(holds.at(-1)).toBe(true)
    move(77, 19)
    expect(holds.at(-1)).toBe(true)
    // ...and then nothing more (it left the page onto the buttons): still held.
    expect(holds.at(-1)).toBe(true)
    move(400, 300)
    expect(holds.at(-1)).toBe(false)
  })

  it('guard: the buttons always shown (no `data-lights-away`): never held', () => {
    const { holds } = setup(false)
    move(62, 19)
    expect(holds.every((h) => h === false)).toBe(true)
  })

  it('guard: closed (unmounted) lets go', () => {
    const { r, holds, Peek } = setup(true)
    move(62, 19)
    r.rerender(<Peek on={false} />)
    expect(holds.at(-1)).toBe(false)
  })
})
