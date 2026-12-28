// Characters nobody sees, or that move the text around them: control and
// format characters (direction marks, zero-width ones, tags) and the line
// and paragraph separators.
const UNSEEN = /[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu
// Joiners belong to a word or an emoji: only between two such characters.
const JOINS = /[\p{L}\p{M}\p{Extended_Pictographic}\uFE0F]/u

/** Text somebody else wrote, as text: a line break is drawn as one (\u21B5) and a
 *  character that can't be seen by its number, so nothing in it can start a
 *  line, turn the direction around or hide. */
export function asPlainText(text: string): string {
  return text.replace(/\r\n?/g, '\n').replace(UNSEEN, (c, at: number, all: string) => {
    if (c === '\n') return ' \u21B5 '
    if (c === '\t') return ' '
    if ((c === '\u200C' || c === '\u200D') && JOINS.test([...all.slice(Math.max(0, at - 2), at)].at(-1) ?? '') && JOINS.test([...all.slice(at + 1, at + 3)][0] ?? '')) return c
    return `[U+${(c.codePointAt(0) ?? 0).toString(16).toUpperCase().padStart(4, '0')}]`
  })
}
