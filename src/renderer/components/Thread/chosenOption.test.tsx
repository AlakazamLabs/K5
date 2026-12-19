// @vitest-environment jsdom
// In the Terminal look a chosen option is solid accent: its words and its
// letter are the on-accent ink (they were the card's own ink and the accent
// itself: dark on dark blue in light, and a letter that couldn't be seen).
import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'
import { ChoiceCard } from '@/components/SessionView/ChoiceCard'
import { THREAD_CHAMFER_CSS, THREAD_ZEN_SCOPE_ATTR } from './chamfer'

afterEach(() => {
  cleanup()
  document.documentElement.removeAttribute('data-style')
})

function inks(style: string): { chosen: string[]; other: string[] } {
  document.documentElement.setAttribute('data-style', style)
  render(
    <div {...{ [THREAD_ZEN_SCOPE_ATTR]: '' }}>
      <style>{THREAD_CHAMFER_CSS}</style>
      <ChoiceCard options={[{ label: 'Archive' }, { label: 'Shared' }]} allowCustom={false} status="answered" answer="Archive" answeredBy="ada" from="harbor" onPick={() => undefined} />
    </div>,
  )
  const ink = (chip: HTMLElement): string[] => [chip, ...Array.from(chip.querySelectorAll('span'))].map((el) => getComputedStyle(el).color)
  const [a, b] = screen.getAllByTestId('thread-choice-chip')
  return { chosen: ink(a!), other: ink(b!) }
}

describe('a chosen option', () => {
  it('Terminal: the words and the letter are the on-accent ink; the others keep theirs', () => {
    const { chosen, other } = inks('terminal')
    expect(chosen).toHaveLength(3)
    for (const c of chosen) expect(c).toContain('--color-on-accent')
    for (const c of other) expect(c).not.toContain('on-accent')
  })

  it('Glass tints it, so it keeps its own ink', () => {
    for (const c of inks('glass').chosen) expect(c).not.toContain('on-accent')
  })
})
