// @vitest-environment jsdom
// 0.46.3: a settings (action) card the person answered shows what K2 did,
// from the doc's `choice.action.result.message`, as a small muted line under
// the chosen option. Every other card looks exactly as before: the chips
// stay the card's direct children and no result line exists.
import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { ChoiceCard } from './ChoiceCard'
import { applyOverlayFrame } from './overlayThread'
import { THREAD_CHAMFER_CSS } from '@/components/Thread/chamfer'
import { THREAD_CARD_TOKENS, THREAD_ZEN_DESKTOP_TOKENS } from '@/components/Thread/ThreadZenKit'

afterEach(() => cleanup())

const OPTIONS = [{ label: 'Keep as mine' }, { label: 'Leave it as builder’s' }]
const KEPT = 'Kept as yours. Undo in Settings → Gardens → Local Data.'

describe('ChoiceCard: a settings card’s result line', () => {
  it('an answered card with a result shows it under the chosen option, muted', () => {
    render(<ChoiceCard options={OPTIONS} allowCustom={false} status="answered" answer="Keep as mine" resultMessage={KEPT} onPick={() => undefined} />)
    const line = screen.getByTestId('thread-choice-result')
    expect(line.textContent).toBe(KEPT)
    expect(line.className).toContain('--thread-card-muted')
    // Right under the chosen chip, in the same wrapper.
    const chosen = line.previousElementSibling as HTMLElement
    expect(chosen.getAttribute('data-label')).toBe('Keep as mine')
    expect(chosen.getAttribute('data-selected')).toBe('true')
  })

  it('a card without a result (every card that has no action) looks as before', () => {
    for (const status of ['pending', 'answered', 'voided', 'expired']) {
      cleanup()
      render(
        <ChoiceCard options={OPTIONS} allowCustom={false} status={status} answer={status === 'answered' ? 'Keep as mine' : null} onPick={() => undefined} />,
      )
      expect(screen.queryByTestId('thread-choice-result'), status).toBeNull()
      const card = screen.getByTestId('thread-choice-card')
      const chips = screen.getAllByTestId('thread-choice-chip')
      expect(chips.every((c) => c.parentElement === card), status).toBe(true)
    }
  })

  it('a result never shows on a pending card or under the option not chosen', () => {
    render(<ChoiceCard options={OPTIONS} allowCustom={false} status="pending" resultMessage={KEPT} onPick={() => undefined} />)
    expect(screen.queryByTestId('thread-choice-result')).toBeNull()
  })
})

describe('overlay docs: action.result.message → choice.resultMessage', () => {
  const frame = (choice: Record<string, unknown>) =>
    applyOverlayFrame([], { collection: 'thread', seq: 1, id: 'c1', doc: { id: 'c1', kind: 'choice', from: 'k2', choice: choice as never } }, 1)

  it('a settings card carries the message; a card without an action has no field at all', () => {
    const base = { prompt: 'Keep it?', options: OPTIONS, allow_custom: false, status: 'answered', answer: 'Keep as mine' }
    const kept = frame({ ...base, action: { id: 'zen.widget.keep', params: { widget: 'board' }, result: { kept: true, message: KEPT } } })
    expect(kept[0].doc.choice?.resultMessage).toBe(KEPT)
    const plain = frame(base)
    expect(plain[0].doc.choice).toBeTruthy()
    expect('resultMessage' in (plain[0].doc.choice as object)).toBe(false)
    const pending = frame({ ...base, status: 'pending', action: { id: 'zen.widget.keep', params: {} } })
    expect('resultMessage' in (pending[0].doc.choice as object)).toBe(false)
  })
})

describe('guard: an option’s letter reads on the option’s fill in Terminal', () => {
  const repo = join(__dirname, '..', '..', '..', '..')
  const color = (id: string): Record<string, string> =>
    Object.fromEntries(
      Object.entries(JSON.parse(readFileSync(join(repo, 'styles', 'terminal', 'palettes', `${id}.json`), 'utf8')).color as Record<string, { $value: string }>).map(
        ([k, v]) => [k, v.$value],
      ),
    )
  const lum = (h: string): number => {
    const [r, g, b] = [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16) / 255).map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4))
    return 0.2126 * r + 0.7152 * g + 0.0722 * b
  }
  const ratio = (a: string, b: string): number => {
    const [hi, lo] = [lum(a), lum(b)].sort((x, y) => y - x)
    return (hi + 0.05) / (lo + 0.05)
  }

  it('an open option is filled with the card’s edge, and its letter takes the secondary words, 4.5:1 on that fill', () => {
    render(<ChoiceCard options={OPTIONS} allowCustom={false} status="pending" answer={null} onPick={() => undefined} />)
    const chip = screen.getAllByTestId('thread-choice-chip')[0]
    // The fill is a real colour, not see-through: hover and focus then draw an outline only.
    expect(chip.style.getPropertyValue('--ch-fill')).toBe('var(--thread-card-border,var(--color-border))')
    expect(chip.querySelector('[data-choice-letter]')?.textContent).toBe('A')
    expect(THREAD_CHAMFER_CSS).toContain(
      '[data-testid="thread-choice-chip"][data-chamfer]:not([data-selected="true"]) [data-choice-letter] { color: var(--zen-text-secondary,',
    )
    // The Thread box's tokens: the card's edge is the border, the secondary words the palette's.
    expect((THREAD_CARD_TOKENS as Record<string, string>)['--thread-card-border']).toBe('var(--zen-border)')
    expect((THREAD_ZEN_DESKTOP_TOKENS as Record<string, string>)['--zen-border']).toBe('var(--color-border)')
    expect((THREAD_ZEN_DESKTOP_TOKENS as Record<string, string>)['--zen-text-secondary']).toBe('var(--color-text-secondary)')
    for (const id of ['charcoal', 'paper']) {
      const p = color(id)
      expect(ratio(p['text-secondary'], p['border']), id).toBeGreaterThanOrEqual(4.5)
    }
  })

  it('the chosen option is the accent fill, the one made to carry on-accent words', () => {
    render(<ChoiceCard options={OPTIONS} allowCustom={false} status="answered" answer="Keep as mine" onPick={() => undefined} />)
    const chosen = screen.getAllByTestId('thread-choice-chip').find((c) => c.getAttribute('data-selected') === 'true')!
    expect(chosen.style.getPropertyValue('--ch-edge')).toContain('--thread-card-accent-fill')
    expect(THREAD_CHAMFER_CSS).toContain('[data-selected="true"] { --ch-fill: var(--ch-edge)')
    // Glass: the chosen letter takes the chosen label's words, not the accent on its own tint.
    const letter = chosen.querySelector<HTMLElement>('[data-choice-letter]')!
    expect(letter.className).toContain('text-[var(--thread-card-text,')
    expect(letter.className).not.toContain('--thread-card-accent')
    expect(chosen.className).toContain('text-[var(--thread-card-text,')
  })

  it('hover outlines an option in the accent as text (it reads on every ground), not the raw accent', () => {
    expect(THREAD_CHAMFER_CSS).toContain(
      '[data-testid="thread-choice-chip"][data-chamfer]:hover:not(:disabled) { --ch-edge: var(--thread-card-link, var(--thread-card-accent, var(--color-accent))) !important; }',
    )
    expect((THREAD_CARD_TOKENS as Record<string, string>)['--thread-card-link']).toBe('var(--zen-link, var(--zen-accent))')
    expect((THREAD_ZEN_DESKTOP_TOKENS as Record<string, string>)['--zen-link']).toBe('var(--color-accent-text, var(--color-accent))')
  })
})
