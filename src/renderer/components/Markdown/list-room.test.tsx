// @vitest-environment jsdom
// A list keeps exactly the room its own markers need: a numbered list's left
// room is its widest number's digits plus ". ", in the body font's own digit
// width (`ch`), so 1-9 sit close, 10 and 100 never clip (a chat body cuts
// its sides), and bullets and numbers step in by one rule. Gardens keep the
// room they always had. jsdom has no layout, so the room is read from the
// rules; the pictures measure it in a real browser.
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import remarkGfm from 'remark-gfm'
import Markdown, { orderedListDigits } from './Markdown'
import { MarkdownInGardenContext } from './garden-scope'
import { ChatMessageBody } from '@/components/common/ChatMessage'
import { MemoizedMarkdown } from '@/components/FileViewerPane/MarkdownPreview'

vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({ writeText: vi.fn(async () => undefined) }))

const repo = join(__dirname, '..', '..', '..', '..')
const strip = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, ' ')
const globals = strip(readFileSync(join(repo, 'src/renderer/globals.css'), 'utf8'))

const ROOM_SEL = ':is(.markdown-content, .chat-markdown) :is(ul, ol):where(:not([data-zen-root] *))'

/** The body of the rule whose selector is exactly `sel`, at a line start. */
function rule(sel: string): string {
  const at = globals.indexOf(`\n${sel} {`)
  expect(at, `no rule for ${sel}`).toBeGreaterThanOrEqual(0)
  return globals.slice(at + 1, globals.indexOf('}', at) + 1)
}

/** Every rule (selector, body) that sets a list's left padding. */
function listPaddingRules(): Array<{ sel: string; body: string; at: number }> {
  const out: Array<{ sel: string; body: string; at: number }> = []
  for (const m of globals.matchAll(/([^{}]*)\{([^{}]*)\}/g)) {
    const sel = m[1].trim()
    if (!/padding-left/.test(m[2])) continue
    if (!/(markdown-content|chat-markdown)/.test(sel)) continue
    if (!/\b(ul|ol)\b/.test(sel)) continue
    out.push({ sel, body: m[2], at: m.index ?? 0 })
  }
  return out
}

const digitsOf = (ol: Element): string => (ol as HTMLElement).style.getPropertyValue('--md-ol-digits').trim()

afterEach(cleanup)

describe('markdown list room', () => {
  it('guard: each numbered list carries its widest number\'s digits: 1-3 one, 8-11 two, 99-101 three', () => {
    const { container } = render(
      <Markdown remarkPlugins={[remarkGfm]}>
        {'1. a\n2. b\n3. c\n\ntext\n\n8. e\n9. f\n10. g\n11. h\n\ntext\n\n99. x\n100. y\n101. z\n\ntext\n\n98. p\n99. q\n100. r\n101. s'}
      </Markdown>,
    )
    const ols = [...container.querySelectorAll('ol')]
    expect(ols).toHaveLength(4)
    expect(ols.map(digitsOf)).toEqual(['1', '2', '3', '3'])
    // The numbering itself is the browser's, from start: unchanged.
    expect(ols.map((o) => o.getAttribute('start'))).toEqual([null, '8', '99', '98'])
  })

  it('guard: the widest number counts the list\'s own items, and the way it counts', () => {
    expect(orderedListDigits(1, 9)).toBe(1)
    expect(orderedListDigits(1, 10)).toBe(2)
    expect(orderedListDigits(9, 1)).toBe(1)
    expect(orderedListDigits(9, 2)).toBe(2)
    expect(orderedListDigits(99, 3)).toBe(3)
    expect(orderedListDigits(0, 1)).toBe(1)
    expect(orderedListDigits(1, 0)).toBe(1)
    expect(orderedListDigits(10, 3, true)).toBe(2)
    expect(orderedListDigits(2, 4, true)).toBe(2) // 2, 1, 0, -1
    // A nested list is its own list: only its own items count.
    const { container } = render(
      <Markdown remarkPlugins={[remarkGfm]}>{'8. a\n9. b\n10. c\n    1. x\n    2. y'}</Markdown>,
    )
    const [outer, inner] = [...container.querySelectorAll('ol')]
    expect(digitsOf(outer)).toBe('2')
    expect(digitsOf(inner)).toBe('1')
  })

  it('guard: the Thread, a chat message and MarkdownPreview all get the room', () => {
    for (const body of [<ChatMessageBody text={'8. a\n9. b\n10. c'} />, <MemoizedMarkdown content={'8. a\n9. b\n10. c'} />]) {
      const { container, unmount } = render(body)
      expect(digitsOf(container.querySelector('ol')!)).toBe('2')
      unmount()
    }
  })

  it('guard: a marker never clips: the room is the digits plus ". " in the body font\'s own digit width', () => {
    const body = rule(ROOM_SEL)
    // Each list sets its own count first; the wrapper's inline value wins on
    // a numbered list, so a nested list never takes its parent's width.
    expect(body).toMatch(/--md-ol-digits: 1;/)
    const m = /padding-left: calc\(var\(--md-ol-digits\) \* ([\d.]+)ch \+ ([\d.]+)ch\);/.exec(body)
    expect(m, body).not.toBeNull()
    // In a monospace body (Meslo) every character is 1ch: the number, then
    // "." and the space, all inside the room. A proportional body's "." and
    // space are narrower than a digit, so it has more to spare.
    expect(Number(m![1])).toBeGreaterThanOrEqual(1)
    expect(Number(m![2])).toBeGreaterThanOrEqual(2)
    // Not much more: a short list sits close (no fixed 3em room).
    expect(Number(m![2])).toBeLessThanOrEqual(2.5)
    // The chat body still cuts its sides, which is why the room has to fit.
    expect(rule('.chat-markdown')).toMatch(/overflow-x: clip;/)
  })

  it('guard: bullets and numbers step in by the same rule, nested or not', () => {
    // One rule for both kinds, in both bodies; nothing after it outside a
    // Garden sets a list's left room another way.
    const rules = listPaddingRules()
    const room = rules.find((r) => r.sel === ROOM_SEL)
    expect(room).toBeDefined()
    for (const r of rules) {
      if (r === room) continue
      // The room rule comes after every other list room rule, at equal weight,
      // so outside a Garden it wins; the task list's own room (a class) stays.
      if (r.sel.includes('[data-zen-root] *)') || r.sel.includes('.contains-task-list')) continue
      expect(r.at, `${r.sel} comes after the room rule`).toBeLessThan(room!.at)
      expect(r.sel, r.sel).toMatch(/^\.(markdown-content|chat-markdown) (ul|ol)(,\s*\.(markdown-content|chat-markdown) (ul|ol))*$/)
    }
    // A bullet list has no count of its own, so it takes a one-digit list's
    // room: bullets and 1-9 at one level start their words together.
    const { container } = render(<ChatMessageBody text={'1. Plan\n   - notes\n   - checks\n2. Ship\n   1. tag\n   2. publish'} />)
    const nestedUl = container.querySelector('ol li ul') as HTMLElement
    const nestedOl = container.querySelector('ol li ol') as HTMLElement
    expect(nestedUl.style.getPropertyValue('--md-ol-digits')).toBe('')
    expect(digitsOf(nestedOl)).toBe('1')
  })

  it('guard: Gardens keep the room they always had', () => {
    const { container } = render(
      <MarkdownInGardenContext.Provider value={true}>
        <div data-zen-root="">
          <ChatMessageBody text={'8. a\n9. b\n10. c'} />
        </div>
      </MarkdownInGardenContext.Provider>,
    )
    expect(digitsOf(container.querySelector('ol')!)).toBe('')
    expect(rule('.chat-markdown ol:where([data-zen-root] *)')).toMatch(/padding-left: 3em;/)
    expect(rule('.chat-markdown ul,\n.chat-markdown ol')).toMatch(/padding-left: 1\.2em;/)
    expect(rule('.markdown-content ul')).toMatch(/padding-left: 24px;/)
    expect(rule('.markdown-content ol')).toMatch(/padding-left: 24px;/)
    expect(ROOM_SEL).toMatch(/:where\(:not\(\[data-zen-root\] \*\)\)$/)
  })
})
