// @vitest-environment jsdom
// A numbered list that goes on at 6 or 10 right under a line of text is
// still a list in a chat message; a sentence that wraps onto a line
// starting with a number stays a sentence.
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { ChatMessageBody } from './ChatMessage'
import { chatListRuns } from './chat-list-runs'

vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({ writeText: vi.fn(async () => undefined) }))

afterEach(cleanup)

const SECTIONS = [
  'Here is where things stand.',
  '',
  '**Section one**',
  '1. alpha one',
  '2. alpha two',
  '3. alpha three',
  '4. alpha four',
  '5. alpha five',
  '',
  '**Section two**',
  '6. beta six',
  '7. beta seven',
  '8. beta eight',
  '9. beta nine',
  '',
  '**Section three**',
  '10. gamma ten',
  '11. gamma eleven',
  '12. gamma twelve',
  '13. gamma thirteen',
  '14. gamma fourteen',
  '',
  'Pick the numbers you want.',
].join('\n')

function lists(container: HTMLElement): Array<{ start: string | null; items: string[] }> {
  return [...container.querySelectorAll('ol')].map((ol) => ({
    start: ol.getAttribute('start'),
    items: [...ol.children].map((li) => {
      expect(li.tagName).toBe('LI')
      return li.textContent?.trim() ?? ''
    }),
  }))
}

describe('numbered lists under a line of text', () => {
  it('a list that goes on at 6 and at 10 under a bold line is a real list each time', () => {
    const { container } = render(<ChatMessageBody text={SECTIONS} />)
    const found = lists(container)
    expect(found).toHaveLength(3)
    expect(found[0]).toEqual({
      start: null,
      items: ['alpha one', 'alpha two', 'alpha three', 'alpha four', 'alpha five'],
    })
    expect(found[1]).toEqual({ start: '6', items: ['beta six', 'beta seven', 'beta eight', 'beta nine'] })
    expect(found[2]).toEqual({
      start: '10',
      items: ['gamma ten', 'gamma eleven', 'gamma twelve', 'gamma thirteen', 'gamma fourteen'],
    })
    // The bold lines stay their own paragraphs, outside every list.
    for (const head of ['Section one', 'Section two', 'Section three']) {
      const strong = [...container.querySelectorAll('strong')].find((s) => s.textContent === head)
      expect(strong?.closest('li')).toBeNull()
      expect(strong?.closest('p')).not.toBeNull()
    }
  })

  it('a list under a line goes on when the next number follows, with no earlier list', () => {
    const { container } = render(<ChatMessageBody text={'Next up:\n4. delta four\n5. delta five'} />)
    expect(lists(container)).toEqual([{ start: '4', items: ['delta four', 'delta five'] }])
    expect(container.querySelector('p')?.textContent).toBe('Next up:')
  })

  it('an earlier list that ended at the number before is enough for a single item', () => {
    const text = '1. alpha one\n2. alpha two\n\n**Then**\n3. alpha three'
    const { container } = render(<ChatMessageBody text={text} />)
    expect(lists(container)).toEqual([
      { start: null, items: ['alpha one', 'alpha two'] },
      { start: '3', items: ['alpha three'] },
    ])
  })

  it('prose stays prose: a wrapped line that starts with a year, a lone date line', () => {
    const year = 'We kept the numbers from\n2024. It was a good year for the plan.'
    expect(chatListRuns(year)).toBe(year)
    const a = render(<ChatMessageBody text={year} />)
    expect(a.container.querySelector('ol')).toBeNull()
    expect(a.container.querySelector('p')?.textContent).toContain('2024. It was a good year')
    a.unmount()

    const date = 'The notes say the walk was on\n14. December was cold'
    expect(chatListRuns(date)).toBe(date)
    const b = render(<ChatMessageBody text={date} />)
    expect(b.container.querySelector('ol')).toBeNull()
    expect(b.container.querySelector('p')?.textContent).toContain('14. December was cold')
  })

  it('prose stays prose even after an earlier list, when the number does not go on from it', () => {
    const text = '1. alpha one\n2. alpha two\n\nThat was in\n2024. It was a good year'
    expect(chatListRuns(text)).toBe(text)
    const { container } = render(<ChatMessageBody text={text} />)
    expect(container.querySelectorAll('ol')).toHaveLength(1)
    expect(container.querySelector('p')?.textContent).toContain('2024. It was a good year')
  })

  it('with a blank line before the list, nothing changes', () => {
    const text = '**Section two**\n\n6. beta six\n7. beta seven\n\n**Section three**\n\n10. gamma ten\n11. gamma eleven'
    expect(chatListRuns(text)).toBe(text)
    const { container } = render(<ChatMessageBody text={text} />)
    expect(lists(container)).toEqual([
      { start: '6', items: ['beta six', 'beta seven'] },
      { start: '10', items: ['gamma ten', 'gamma eleven'] },
    ])
  })

  it('a list already inside a list is left to Markdown', () => {
    const text = '1. alpha one\n2. alpha two\n3. alpha three'
    expect(chatListRuns(text)).toBe(text)
    const nested = 'Plan:\n1. alpha one\n   2. not a new run\n2. alpha two'
    expect(chatListRuns(nested)).toBe(nested)
  })

  it('an item with a second line, indented or not, keeps its list tight', () => {
    for (const text of [
      '1. alpha one\n   more about it\n2. alpha two',
      '1. alpha one\nmore about it\n2. alpha two',
      'Plan:\n1. alpha one\nmore about it\n2. alpha two\n3. alpha three',
    ]) {
      expect(chatListRuns(text)).toBe(text)
      const { container, unmount } = render(<ChatMessageBody text={text} />)
      expect(container.querySelectorAll('ol')).toHaveLength(1)
      expect(container.querySelectorAll('ol > li').length).toBeGreaterThanOrEqual(2)
      // A tight list: no item holds a paragraph of its own.
      expect(container.querySelector('li > p')).toBeNull()
      unmount()
    }
  })

  it('the same shape inside a quote or inside a list item is left to Markdown', () => {
    const quote = '> **Section two**\n> 6. beta six\n> 7. beta seven'
    expect(chatListRuns(quote)).toBe(quote)
    const nested = '1. alpha one\n   **Section two**\n   6. beta six\n   7. beta seven\n2. alpha two'
    expect(chatListRuns(nested)).toBe(nested)
  })

  it('a numbered line left as prose does not stop the list right after it', () => {
    const text = 'Some text from\n2024. It was a good year\n6. beta six\n7. beta seven'
    expect(chatListRuns(text)).toBe('Some text from\n2024. It was a good year\n\n6. beta six\n7. beta seven')
    const { container } = render(<ChatMessageBody text={text} />)
    expect(lists(container)).toEqual([{ start: '6', items: ['beta six', 'beta seven'] }])
    expect(container.querySelector('p')?.textContent).toContain('2024. It was a good year')
  })

  it('numbered lines left as prose are not an earlier list for a later line', () => {
    const text = 'Some text\n5. alpha five\n9. alpha nine\n\nMore text\n10. gamma ten'
    expect(chatListRuns(text)).toBe(text)
    const { container } = render(<ChatMessageBody text={text} />)
    expect(container.querySelector('ol')).toBeNull()
  })

  it('fenced code is never touched', () => {
    const text = 'Run this:\n```\n**Section two**\n6. beta six\n7. beta seven\n```\nand then:\n~~~\nnote\n6. beta six\n7. beta seven\n~~~'
    expect(chatListRuns(text)).toBe(text)
    const { container } = render(<ChatMessageBody text={text} />)
    expect(container.querySelector('ol')).toBeNull()
    const pres = container.querySelectorAll('pre')
    expect(pres).toHaveLength(2)
    expect(pres[0].textContent).toContain('**Section two**\n6. beta six\n7. beta seven')
    expect(pres[1].textContent).toContain('note\n6. beta six\n7. beta seven')
  })

  it('a code span open across the line break is not cut', () => {
    const text = 'Type `printf\n6. beta six` and\n7. beta seven'
    expect(chatListRuns(text)).toBe(text)
  })

  it('a double-backtick code span open across the line break is not cut', () => {
    const text = 'Run ``echo\n6. beta six`` and\n7. beta seven'
    expect(chatListRuns(text)).toBe(text)
    // An escaped backtick opens no span, so the list after it still moves.
    expect(chatListRuns('Use \\` here\n6. beta six\n7. beta seven')).toBe('Use \\` here\n\n6. beta six\n7. beta seven')
  })

  it('a table without outer pipes is never cut', () => {
    // Rows after the delimiter row are table rows: nothing is moved. (A row
    // with no outer pipe that starts "6. " is a list to Markdown itself,
    // which ends the table there; that is left as Markdown has it.)
    const text = 'Item | Status\n--- | ---\n6. beta six | done\n7. beta seven | pending'
    expect(chatListRuns(text)).toBe(text)
    const rows = 'Item | Status\n:--- | ---:\nalpha | done\nbeta | pending\n\n**Next**\n6. beta six\n7. beta seven'
    expect(chatListRuns(rows)).toBe(
      'Item | Status\n:--- | ---:\nalpha | done\nbeta | pending\n\n**Next**\n\n6. beta six\n7. beta seven',
    )
    const { container } = render(<ChatMessageBody text={rows} />)
    expect(container.querySelectorAll('tbody tr')).toHaveLength(2)
    expect(lists(container)).toEqual([{ start: '6', items: ['beta six', 'beta seven'] }])
    // A bold line with a pipe in it is still a plain line above a list.
    const head = '**Part A | Part B**\n6. beta six\n7. beta seven'
    expect(chatListRuns(head)).toBe('**Part A | Part B**\n\n6. beta six\n7. beta seven')
  })

  it('a thematic break with trailing spaces is not a bullet', () => {
    const text = 'Intro\n- - - \nMore text\n6. beta six\n7. beta seven'
    expect(chatListRuns(text)).toBe('Intro\n- - - \nMore text\n\n6. beta six\n7. beta seven')
    const crlf = 'Intro\n- - -\r\nMore text\n6. beta six\n7. beta seven'
    expect(chatListRuns(crlf)).toBe('Intro\n- - -\r\nMore text\n\n6. beta six\n7. beta seven')
  })

  it('the next number counts across one blank line, not across a blank line and indented code', () => {
    expect(chatListRuns('**Section two**\n6. beta six\n\n7. beta seven')).toBe(
      '**Section two**\n\n6. beta six\n\n7. beta seven',
    )
    const prose = 'The note mentions\n2. It failed.\n\n    run the check\n3. Next step'
    expect(chatListRuns(prose)).toBe(prose)
    const twoBlanks = 'The note mentions\n2. It failed.\n\n\n3. Next step'
    expect(chatListRuns(twoBlanks)).toBe(twoBlanks)
  })

  it('rules, underlines and table rows: tabs, CRLF, *** and ___, and 4 spaces in', () => {
    const list = '\n6. beta six\n7. beta seven'
    const moved = '\n\n6. beta six\n7. beta seven'
    // A rule or a heading underline ends the paragraph; the list under the
    // next line of text moves.
    for (const rule of ['***', '___', '* * *', '-\t-\t-\t', '- - - \r', '---']) {
      expect(chatListRuns(`Intro\n${rule}\nMore text${list}`)).toBe(`Intro\n${rule}\nMore text${moved}`)
    }
    // Four spaces in is not a rule: it is text of the paragraph above.
    const indented = `Intro\n    ---${list}`
    expect(chatListRuns(indented)).toBe(indented)
    // Tables with and without outer pipes, with CRLF line ends and tabs.
    for (const table of [
      'Item | Status\r\n--- | ---\r\n6. beta six | done\r\n7. beta seven | pending',
      'Item\t|\tStatus\n---\t|\t---\n6. beta six | done\n7. beta seven | pending',
      '| Item | Status |\r\n| :--- | ---: |\r\n6. beta six | done\r\n7. beta seven | pending',
    ]) {
      expect(chatListRuns(table)).toBe(table)
    }
  })

  // Each pattern below once backtracked over a long run of spaces, taking
  // close to half a second on one such line. The bounds are generous.
  const spaces = ' '.repeat(30000)
  function timed(text: string): { out: string; ms: number } {
    const t0 = performance.now()
    const out = chatListRuns(text)
    return { out, ms: performance.now() - t0 }
  }

  it('a long run of spaces after a rule-like line stays fast', () => {
    for (const line of [`- - -${spaces}x`, `***${spaces}x`]) {
      const text = `Intro\n${line}\n6. beta six\n7. beta seven`
      const { out, ms } = timed(text)
      expect(out.split('\n')).toContain(line)
      expect(ms).toBeLessThan(300)
    }
  })

  it('a long run of spaces after a table-like line stays fast', () => {
    for (const line of [`--- | ---${spaces}x`, `| --- | ---${spaces}x`, `${spaces}x`]) {
      const text = `Intro\n${line}\n6. beta six\n7. beta seven`
      const { out, ms } = timed(text)
      expect(out.split('\n')).toContain(line)
      expect(ms).toBeLessThan(300)
    }
  })

  it('a long run of spaces after an underline-like line stays fast', () => {
    for (const line of [`___${spaces}x`, `=${spaces}x`, `--${spaces}x`]) {
      const text = `Intro\n${line}\n6. beta six\n7. beta seven`
      const { out, ms } = timed(text)
      expect(out.split('\n')).toContain(line)
      expect(ms).toBeLessThan(300)
    }
  })

  it('a long paste of numbered lines that do not follow on stays fast and unchanged', () => {
    const lines = ['Intro line for a long paste']
    for (let k = 1; k <= 5000; k++) lines.push(`${k * 10}. step ${k * 10} of the long paste with some words after it`)
    const text = lines.join('\n')
    const t0 = performance.now()
    const out = chatListRuns(text)
    const ms = performance.now() - t0
    expect(out).toBe(text)
    // Generous on purpose: the pass is linear and takes a few ms; reading
    // the whole paragraph again on each numbered line took seconds.
    expect(ms).toBeLessThan(500)
  })
})
