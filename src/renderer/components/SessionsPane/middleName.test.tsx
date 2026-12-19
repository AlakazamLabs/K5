// @vitest-environment jsdom
import { afterEach, describe, it, expect } from 'vitest'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { cleanup, render } from '@testing-library/react'
import { MiddleName, nameTail } from './middleName'

describe('MiddleName', () => {
  afterEach(cleanup)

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

  it('guard: screen readers hear the whole name once; the cut parts are hidden from them', () => {
    const { container } = render(<MiddleName name="grader-a11y" />)
    const sr = container.querySelector('.sr-only')!
    expect(sr.textContent).toBe('grader-a11y')
    expect(container.querySelector('[data-name-head]')!.getAttribute('aria-hidden')).toBe('true')
    expect(container.querySelector('[data-name-tail]')!.getAttribute('aria-hidden')).toBe('true')
    expect(container.querySelector('[data-name-tail]')!.textContent).toBe('a11y')
  })

  it('guard: a name that is not cut is one plain text, with no copy for screen readers', () => {
    const { container } = render(<MiddleName name="website" />)
    expect(container.textContent).toBe('website')
    expect(container.querySelector('.sr-only')).toBeNull()
    expect(container.querySelector('[aria-hidden]')).toBeNull()
  })

  it('guard: a space before the tail is kept ("Website Bot" never reads "WebsiteBot")', () => {
    expect(nameTail('Website Bot')).toBe('Bot')
    const { container } = render(<MiddleName name="Website Bot" />)
    expect(container.querySelector('[data-name-head]')!.textContent).toBe('Website ')
    const css = readFileSync(join(__dirname, 'sessions-pane.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
    expect(css).toMatch(/\[data-name-head\]\s*\{[^}]*white-space:\s*pre\s*;/)
  })

  it('guard: a cut never splits a character (emoji stay whole)', () => {
    const name = 'abcdefghijk\u{1F680}xyz'
    const tail = nameTail(name)
    expect(tail).toBe('\u{1F680}xyz')
    expect(name.endsWith(tail)).toBe(true)
    for (const part of [tail, name.slice(0, name.length - tail.length)]) {
      expect(part).not.toMatch(/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/)
    }
    // A family emoji (one character of several code points) counts as one.
    expect(nameTail('team-\u{1F468}\u200D\u{1F469}\u200D\u{1F467}')).toBe('\u{1F468}\u200D\u{1F469}\u200D\u{1F467}')
  })

  it('guard: only the head gives way; the tail never shrinks (CSS only, nothing measured)', () => {
    const css = readFileSync(join(__dirname, 'sessions-pane.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
    expect(css).toMatch(/\[data-name-head\]\s*\{[^}]*text-overflow:\s*ellipsis/)
    expect(css).toMatch(/\[data-name-tail\]\s*\{[^}]*flex:\s*none/)
    const src = readFileSync(join(__dirname, 'middleName.tsx'), 'utf8')
    expect(src).not.toMatch(/getBoundingClientRect|offsetWidth|clientWidth|ResizeObserver|useLayoutEffect/)
  })
})
