// @vitest-environment jsdom
import { describe, it, expect } from 'vitest'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { render } from '@testing-library/react'
import { MiddleName, nameTail } from './middleName'

describe('MiddleName', () => {
  it('guard: names that start the same keep their different ends', () => {
    expect(nameTail('grader-a11y')).toBe('a11y')
    expect(nameTail('grader-theme')).toBe('theme')
    expect(nameTail('grader-spacing')).toBe('spacing')
    expect(nameTail('my_agent.v2')).toBe('v2')
  })

  it('guard: a short name is never split; a long one-word name keeps its last 4', () => {
    expect(nameTail('website')).toBe('')
    expect(nameTail('docs')).toBe('')
    expect(nameTail('averyveryverylongname')).toBe('name')
    // A last word over 8 characters isn't a tail: the last 4 of the name are.
    expect(nameTail('team-infrastructure')).toBe('ture')
    // A name that is only its last word isn't split at a leading dash.
    expect(nameTail('-x')).toBe('')
  })

  it('guard: the whole name stays one text for screen readers and copying', () => {
    const { container } = render(<MiddleName name="grader-a11y" />)
    expect(container.textContent).toBe('grader-a11y')
    expect(container.querySelector('[data-name-tail]')!.textContent).toBe('a11y')
  })

  it('guard: only the head gives way; the tail never shrinks (CSS only, nothing measured)', () => {
    const css = readFileSync(join(__dirname, 'sessions-pane.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
    expect(css).toMatch(/\[data-name-head\]\s*\{[^}]*text-overflow:\s*ellipsis/)
    expect(css).toMatch(/\[data-name-tail\]\s*\{[^}]*flex:\s*none/)
    const src = readFileSync(join(__dirname, 'middleName.tsx'), 'utf8')
    expect(src).not.toMatch(/getBoundingClientRect|offsetWidth|clientWidth|ResizeObserver|useLayoutEffect/)
  })
})
