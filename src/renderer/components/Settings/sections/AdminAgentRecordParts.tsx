// Small pieces the admin agent's three groups share: a time, and the
// agent's own words.

import { useLayoutEffect, useRef, useState } from 'react'
import { agentLookColor } from '@/lib/agent-look'
import { useTip } from '@/lib/tip'
import { useProjectsStore } from '@/stores/projects'
import { localDay, localTime, localWhen, localWhenFull } from '../shared/local-time'

/** A hint line across the whole card: these sentences are short, and a
 *  measure would leave a word or two on a line of their own. */
export const ADMIN_HINT = 'type-hint text-[var(--color-text-secondary)] mt-0.5 leading-relaxed break-words'

/** Longer than any reason or rule the daemon keeps; a cut, not a layout. */
const QUOTE_MAX = 600

export function When({ at, words = localWhen }: { at: number; words?: (ms: number) => string }): React.JSX.Element {
  const tip = useTip()
  return (
    <time dateTime={new Date(at * 1000).toISOString()} title={tip(localWhenFull(at * 1000))} className="tabular-nums whitespace-nowrap">
      {words(at * 1000)}
    </time>
  )
}

/** "Asked 12 times since Dec 23, last 3:40 PM"; over midnight, both with
 *  their day and time. */
export function AskedAgain({ times, first, last }: { times: number; first: number; last: number }): React.JSX.Element {
  const oneDay = new Date(first * 1000).toDateString() === new Date(last * 1000).toDateString()
  return (
    <>
      Asked {times} times since <When at={first} words={oneDay ? localDay : localWhen} />, last <When at={last} words={oneDay ? localTime : localWhen} />
    </>
  )
}

// Characters nobody sees, or that move the text around them: control and
// format characters (direction marks, zero-width ones, tags) and the line
// and paragraph separators.
const UNSEEN = /[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu
// Joiners belong to a word or an emoji: only between two such characters.
const JOINS = /[\p{L}\p{M}\p{Extended_Pictographic}\uFE0F]/u

/** Text an agent wrote, as text: a line break is drawn as one (\u21B5) and a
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

/** A command an answer was about, all of it: wrapped, with its own line
 *  breaks, and past eight lines it scrolls inside its box, where the keyboard
 *  can reach it too; half a line more shows that it goes on. Plain text that can't reach past the box. */
export function Command({ text }: { text: string }): React.JSX.Element {
  const box = useRef<HTMLElement>(null)
  const [scrolls, setScrolls] = useState(false)
  useLayoutEffect(() => {
    const el = box.current
    if (!el) return
    const look = (): void => setScrolls(el.scrollHeight > el.clientHeight)
    look()
    // Narrower, it takes more lines.
    if (typeof ResizeObserver === 'undefined') return
    const seen = new ResizeObserver(look)
    seen.observe(el)
    return () => seen.disconnect()
  }, [text])
  return (
    <code
      ref={box}
      dir="ltr"
      tabIndex={scrolls ? 0 : undefined}
      className="block max-h-[8.5lh] overflow-y-auto whitespace-pre-wrap break-words [overflow-wrap:anywhere] [contain:paint] font-mono type-hint leading-relaxed text-[var(--color-text-secondary)] mt-0.5 rounded-[var(--radius-cell)] focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-offset-2 focus-visible:outline-[var(--color-accent-text)]"
      data-testid="admin-agent-step-command"
    >
      {text.split(/\r\n?|\n/).map(asPlainText).join('\n')}
    </code>
  )
}

/** Text an agent wrote, under a label that says so, in a block of its own: a
 *  quiet ground, an edge that is seen, and the agent's colour at the left, as
 *  its messages have in the Thread. Plain text in one paragraph: no markdown,
 *  no links, no weight and no colour of ours, and it can't reach past its
 *  edge or turn the words around it. */
export function AgentWords({ label, text, agent, testId }: { label: string; text: string; agent: string; testId?: string }): React.JSX.Element | null {
  const color = useProjectsStore((s) => agentLookColor(s.projects.find((p) => p.id === agent)?.color))
  if (!text) return null
  // Cut first: a cut never goes through a character, or through its number.
  const all = [...text]
  const plain = asPlainText(all.slice(0, QUOTE_MAX).join(''))
  return (
    <figure className="mt-1.5 mb-1" data-testid={testId}>
      <figcaption className={ADMIN_HINT}>{label}</figcaption>
      <blockquote
        data-agent-words=""
        className="mt-1 px-3 py-2 overflow-hidden rounded-[var(--radius-cell)] border border-l-4 border-[var(--color-control-edge)] bg-[var(--color-wash-1)] type-hint font-normal leading-relaxed text-[var(--color-text-secondary)] [overflow-wrap:anywhere] [contain:paint]"
        style={color ? { borderLeftColor: color } : undefined}
      >
        <bdi>
          {'\u201c'}
          {all.length > QUOTE_MAX ? `${plain}\u2026` : plain}
          {'\u201d'}
        </bdi>
      </blockquote>
    </figure>
  )
}
