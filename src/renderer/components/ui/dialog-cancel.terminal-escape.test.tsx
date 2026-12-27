// @vitest-environment jsdom
//
// A dialog that holds a terminal (`terminalEscape`): Esc with the cursor in
// the terminal is the terminal's (an agent's question often wants Esc); Esc
// anywhere else in it, the × and a press outside still close it. Without the
// option every Esc closes, as always.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@/lib/browser-overlay', () => ({ useBrowserOverlay: () => {} }))

import { DialogFrame } from '@/components/ui'

afterEach(cleanup)

function Holder({ onCancel, terminalEscape }: { onCancel: () => void; terminalEscape?: true }): React.JSX.Element {
  return (
    <DialogFrame onCancel={onCancel} terminalEscape={terminalEscape} asked>
      <button type="button" data-testid="in-list">website</button>
      <div data-terminal-container="">
        <textarea data-testid="in-terminal" />
      </div>
    </DialogFrame>
  )
}

describe('a dialog with a terminal inside', () => {
  it('guard: Esc in the terminal stays with it; Esc elsewhere in the dialog closes it', () => {
    const onCancel = vi.fn()
    render(<Holder onCancel={onCancel} terminalEscape />)
    fireEvent.keyDown(screen.getByTestId('in-terminal'), { key: 'Escape' })
    expect(onCancel).not.toHaveBeenCalled()
    fireEvent.keyDown(screen.getByTestId('in-list'), { key: 'Escape' })
    expect(onCancel).toHaveBeenCalledTimes(1)
  })

  it('guard: without the option, Esc in a terminal closes the dialog, as before', () => {
    const onCancel = vi.fn()
    render(<Holder onCancel={onCancel} />)
    fireEvent.keyDown(screen.getByTestId('in-terminal'), { key: 'Escape' })
    expect(onCancel).toHaveBeenCalledTimes(1)
  })
})
