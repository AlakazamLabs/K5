// Numbered lists that go on under a line of text.
//
// CommonMark lets a numbered list break into a paragraph only when it
// starts at 1, so a message like
//
//   **Section two**
//   6. first
//   7. second
//
// shows "6. first" and "7. second" as plain lines of the paragraph above:
// the numbers stay, the list's indent is lost. `chatListRuns` puts a blank
// line before such a line, which makes it a list, but only when the text
// says it is one: either an earlier numbered list in the message ended at
// the number just before it, or the line right after it (past its own
// indented lines) carries the next number. A wrapped sentence that happens
// to start "2024. It was" or "14. December" stays prose. Lines inside a
// fenced code block, table rows, and a line inside a code span that is
// still open are never moved, and no line's own text changes. The pass
// reads each character a fixed number of times, so a long paste stays fast
// on every streamed chunk.

/** For each line: is it inside a fenced code block (fence lines included)? */
export function chatFencedLines(lines: readonly string[]): boolean[] {
  const out: boolean[] = []
  let fence: { char: string; len: number } | null = null
  for (const line of lines) {
    // CommonMark fences: up to 3 spaces, then 3+ backticks or tildes; a
    // backtick fence's info string has no backtick; the closing fence is the
    // same character, at least as long, and nothing after it but spaces.
    const m = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(line)
    let inCode = fence !== null
    if (fence) {
      if (m && m[1][0] === fence.char && m[1].length >= fence.len && m[2].trim() === '') fence = null
    } else if (m && !(m[1][0] === '`' && m[2].includes('`'))) {
      fence = { char: m[1][0], len: m[1].length }
      inCode = true
    }
    out.push(inCode)
  }
  return out
}

/** A numbered item with text after it, up to 3 spaces in: indent, number,
 *  delimiter. Only one at the very line start (no indent) is ever moved. */
const ORDERED_ITEM = /^( {0,3})(\d{1,9})([.)])[ \t]+\S/
/** A bullet item with text after it, which may break into a paragraph. */
const BULLET_ITEM = /^ {0,3}[-*+][ \t]+\S/
/** A thematic break such as `* * *` or `- - -`, which is not a bullet.
 *  Every pattern here reads a long run of spaces once (no two parts can
 *  both take the same spaces), so a pasted line of spaces stays fast. */
const RULE = /^ {0,3}(?:(?:\*[ \t]*){3,}|(?:-[ \t]*){3,}|(?:_[ \t]*){3,})\r?$/
/** Any list item marker, numbered or bullet, up to 3 spaces in. */
const ANY_ITEM = /^ {0,3}(?:[-*+]|\d{1,9}[.)])(?:[ \t]|$)/
/** A GFM table's delimiter row, with or without outer pipes: `--- | :---:`. */
const TABLE_DELIMITER = /^ {0,3}(?:\|[ \t]*)?:?-+:?(?:[ \t]*\|[ \t]*:?-+:?)+(?:[ \t]*\|)?[ \t]*\r?$/

/** A line that can only be part of a plain paragraph: not indented, not a
 *  list item, quote, table row, heading, HTML, rule or setext underline. */
function plainLine(line: string): boolean {
  if (/^[ \t]/.test(line)) return false
  if (ANY_ITEM.test(line)) return false
  if (/^[>|#<]/.test(line)) return false
  // A setext underline. (A `***` or `___` rule never gets here: it ends
  // the block first, in chatListRuns.)
  if (/^(?:=+|-+)[ \t]*\r?$/.test(line)) return false
  if (TABLE_DELIMITER.test(line)) return false
  return true
}

const blank = (line: string): boolean => line.trim() === ''

export function chatListRuns(text: string): string {
  if (!/\n\d{1,9}[.)][ \t]/.test(text)) return text
  const lines = text.split('\n')
  const fenced = chatFencedLines(lines)
  const out: string[] = []
  // The number of the last top-level numbered item that really is a list
  // item, with its delimiter; null while there is none.
  let last: { n: number; delim: string } | null = null
  // The current block runs from the last blank line, fence or start:
  // - blockStart: no line of it yet;
  // - runPlain: every line so far reads as plain paragraph text (a numbered
  //   line left as prose counts as text);
  // - inList: Markdown really has a list going in it (a bullet, an item that
  //   starts the block or starts at 1, or one this step moved), so any later
  //   item goes on in that list;
  // - inTable: a table delimiter row came, so the lines after it are rows;
  // - tick: the length of the backtick run that opened a code span still
  //   open at the end of the lines so far, or 0.
  let blockStart = true
  let runPlain = true
  let inList = false
  let inTable = false
  let tick = 0

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]
    // A thematic break (or a `---` under a line, a heading's underline)
    // ends the paragraph, as a blank line does.
    if (fenced[i] || blank(line) || RULE.test(line)) {
      out.push(line)
      blockStart = true
      runPlain = true
      inList = false
      inTable = false
      tick = 0
      continue
    }
    const m = inTable ? null : ORDERED_ITEM.exec(line)
    if (inTable) {
      // A table row: never moved, never a list item.
    } else if (m) {
      const n = Number(m[2])
      const delim = m[3]
      const top = m[1] === ''
      let item = blockStart || n === 1 || inList
      if (
        !item &&
        top &&
        runPlain &&
        tick === 0 &&
        !TABLE_DELIMITER.test(lines[i + 1] ?? '') &&
        (goesOn(last, n, delim) || nextIs(lines, fenced, i, n + 1, delim))
      ) {
        out.push('')
        item = true
      }
      if (item) {
        inList = true
        if (top) last = { n, delim }
      } else if (!top) {
        runPlain = false
      }
      // A top-level numbered line left as prose is paragraph text: it
      // neither starts a list nor stops a later line from being moved.
    } else if (TABLE_DELIMITER.test(line)) {
      inTable = true
      runPlain = false
    } else if (BULLET_ITEM.test(line) && !RULE.test(line)) {
      inList = true
      runPlain = false
    } else if (!plainLine(line)) {
      runPlain = false
    }
    tick = codeSpanAfter(line, tick)
    blockStart = false
    out.push(line)
  }
  return out.join('\n')
}

/** CommonMark code spans, one line at a time: given the length of the
 *  backtick run that opened a span still open before `line` (0 for none),
 *  the same after it. Outside a span a backslash escapes the next
 *  character; inside one only a run of exactly the opening length closes
 *  it. Each character is read once. */
function codeSpanAfter(line: string, open: number): number {
  let i = 0
  while (i < line.length) {
    const ch = line[i]
    if (open === 0 && ch === '\\') {
      i += 2
      continue
    }
    if (ch !== '`') {
      i++
      continue
    }
    let k = 0
    while (i < line.length && line[i] === '`') {
      k++
      i++
    }
    if (open === 0) open = k
    else if (k === open) open = 0
  }
  return open
}

/** An earlier numbered list ended at the number just before this one. */
function goesOn(last: { n: number; delim: string } | null, n: number, delim: string): boolean {
  return last !== null && last.delim === delim && last.n === n - 1
}

/** The next item after line `i` is a top-level numbered item with number
 *  `want`. Between them may come either the item's own indented lines, or
 *  one blank line with nothing indented: anything more (two blank lines, an
 *  indented block after a blank line, a fence) and it is not a run. */
function nextIs(lines: readonly string[], fenced: readonly boolean[], i: number, want: number, delim: string): boolean {
  let blanks = 0
  let indented = false
  for (let j = i + 1; j < lines.length; j++) {
    if (fenced[j]) return false
    const line = lines[j]
    if (blank(line)) {
      if (++blanks > 1 || indented) return false
      continue
    }
    if (/^[ \t]/.test(line)) {
      if (blanks > 0) return false
      indented = true
      continue
    }
    const m = ORDERED_ITEM.exec(line)
    return m !== null && m[1] === '' && Number(m[2]) === want && m[3] === delim
  }
  return false
}
