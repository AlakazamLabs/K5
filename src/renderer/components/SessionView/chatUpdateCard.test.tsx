// @vitest-environment jsdom
// The chat update card (crates/k2-daemon/src/sew/update_card.rs) is an
// ordinary card with an action. No client has code for it, so what is
// checked here is what a client from before it does with it too.
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { PRODUCT_NAME } from '@/lib/brand'
import { ThreadItemRow } from './ThreadOverlayPane'
import { isVoidedHitl, threadItemsFromSnapshot, type OverlayThreadItem } from './overlayThread'

afterEach(() => cleanup())

const READY = 'An update for chat and calls is ready. Chat and calls pause for about 11 seconds while it installs.'
const IN_USE = 'Not updated: a call or recording is running. Try again when it ends.'

function card(choice: Record<string, unknown> = {}): OverlayThreadItem {
  const doc = {
    id: 'tc_update',
    kind: 'choice',
    from: PRODUCT_NAME,
    choice: {
      prompt: READY,
      options: [{ label: 'Update chat and calls' }],
      allow_custom: false,
      status: 'pending',
      action: { id: 'chat.update', params: { version: '1.2.3', step: 'ready', at: 1 }, dedupe: 'chat-update-ready' },
      ...choice,
    },
  }
  return threadItemsFromSnapshot({ conversation_id: 'c', items: [{ collection: 'thread', seq: 7, id: doc.id, doc }] }).items[0]
}

describe('the chat update card', () => {
  it('draws the words, one button and Dismiss', async () => {
    const onAnswer = vi.fn(async () => undefined)
    const onVoid = vi.fn()
    const { container } = render(<ThreadItemRow item={card()} currentAddr="garden" onAnswer={onAnswer} onVoid={onVoid} />)
    expect(screen.getByText(READY)).toBeTruthy()
    expect(container.textContent).toContain(`${PRODUCT_NAME} · `)
    const buttons = screen.getAllByTestId('thread-choice-chip')
    expect(buttons.map((b) => b.getAttribute('data-label'))).toEqual(['Update chat and calls'])
    expect(screen.getByTestId('thread-card-dismiss')).toBeTruthy()
    fireEvent.click(buttons[0])
    await waitFor(() => expect(onAnswer).toHaveBeenCalledTimes(1))
  })

  it('a refusal shows the server’s sentence and the button comes back', async () => {
    const onAnswer = vi.fn(async () => {
      throw new Error(JSON.stringify({ ok: false, error: { code: 'action_failed', hint: IN_USE } }))
    })
    render(<ThreadItemRow item={card()} onAnswer={onAnswer} />)
    fireEvent.click(screen.getByTestId('thread-choice-chip'))
    expect((await screen.findByTestId('thread-choice-error')).textContent).toContain(IN_USE)
    expect((screen.getByTestId('thread-choice-chip') as HTMLButtonElement).disabled).toBe(false)
  })

  it('says how the update goes, then leaves the Thread', () => {
    const answered = { status: 'answered', answer: 'Update chat and calls', action: { id: 'chat.update', params: {}, dedupe: '', result: { message: 'Chat and calls are up to date.' } } }
    render(<ThreadItemRow item={card(answered)} />)
    expect(screen.getByTestId('thread-choice-result').textContent).toBe('Chat and calls are up to date.')
    expect(isVoidedHitl(card({ ...answered, status: 'voided' }).doc)).toBe(true)
  })
})
