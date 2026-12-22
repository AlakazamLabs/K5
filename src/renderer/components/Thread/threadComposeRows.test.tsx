// @vitest-environment jsdom
// The rows that stand on the desktop Thread's message box (the reply bar,
// the file chips, the activity strip) keep one look and one hierarchy:
//   1. Terminal's shapes: a chip's × and its focus ring take the control's
//      corner (square in Terminal), a chip's picture the avatar's (cut).
//   2. A long file name keeps its end: cut from the middle.
//   3. A narrow reply bar keeps the sender's name: the quote goes first,
//      then "Replying to" (the arrow alone).
//   4. The strip's words at the chips' type; one × for every row; the reply
//      bar's Glass edge as the chips' and the strip's.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))

import { THREAD_ZEN_DESKTOP_TOKENS, ThreadAttachmentChip } from './ThreadZenKit'
import { COMPOSE_CHIP_THUMB_PX, ComposeImageThumb } from './ComposeAttach'
import { THREAD_CHAMFER_CSS } from './chamfer'
import { FILE_NAME_TAIL_CHARS, splitFileName } from './ThreadFileName'
import { THREAD_REPLY_BAR_CSS, THREAD_REPLY_BAR_SHORT_PX, ThreadReplyBar } from './ThreadReplyBar'
import { ZenActivityDrawer } from '@/components/Zen/widgets/ZenActivityDrawer'
import { coerceThreadTurn } from '@/components/SessionView/overlayThread'

const dir = dirname(fileURLToPath(import.meta.url))
const generated = readFileSync(join(dir, '../../styles.generated.css'), 'utf8')
const TOKENS = THREAD_ZEN_DESKTOP_TOKENS as Record<string, string>
const LONG = 'Sample Screen Recording 2026-12-17 at 4.14.52 PM.mov'

/** A Style's own value of a radius token in the generated sheet. */
function styleToken(style: string, token: string): string | null {
  const block = generated.split(`[data-style="${style}"] {`)[1]?.split('}')[0] ?? ''
  return block.match(new RegExp(`${token}:\\s*([^;]+);`))?.[1].trim() ?? null
}

afterEach(cleanup)

describe('guard: 1. Terminal shapes on the file chips', () => {
  it("guard: a chip's × takes the control's corner (0 in Terminal, a pill in Glass), so its focus ring is square in Terminal", () => {
    const view = render(<ThreadAttachmentChip name="Sample.txt" onRemove={() => undefined} />)
    const x = view.container.querySelector('[data-zen-attachment-remove]') as HTMLElement
    expect(x.style.borderRadius).toBe('var(--zen-control-radius, 999px)')
    expect(x.className).toContain('k2-focus')
    expect(TOKENS['--zen-control-radius']).toBe('var(--radius-pill)')
    expect(styleToken('terminal', '--radius-pill')).toBe('0px')
    expect(styleToken('glass', '--radius-pill')).toBe('999px')
  })

  it("guard: a chip's picture takes the avatar's corner and Terminal's avatar cut", () => {
    const view = render(<ComposeImageThumb path="/sample/Sample.png" variant="chip" onRemove={() => undefined} />)
    const thumb = view.container.querySelector('[data-compose-chip-thumb]') as HTMLElement
    expect(thumb.style.borderRadius).toBe('var(--zen-avatar-radius, var(--zen-pill-radius, 999px))')
    expect(thumb.style.width).toBe(`${COMPOSE_CHIP_THUMB_PX}px`)
    expect(TOKENS['--zen-avatar-radius']).toBe('var(--radius-avatar)')
    expect(styleToken('terminal', '--radius-avatar')).toBe('0px')
    const rule = THREAD_CHAMFER_CSS.split('\n').find((l) => l.includes('[data-compose-chip-thumb]'))
    expect(rule).toBeDefined()
    expect(rule).toContain('html[data-style="terminal"]')
    expect(rule).toContain('clip-path: polygon(')
    // The same cut as the sender pictures.
    const avatar = THREAD_CHAMFER_CSS.split('\n').find((l) => l.includes('[data-sender-avatar]'))
    expect(avatar).toContain('clip-path: polygon(')
  })
})

describe('guard: 2. a long file name keeps its end', () => {
  it('guard: the name splits before its last characters and its type', () => {
    expect(FILE_NAME_TAIL_CHARS).toBe(10)
    expect(splitFileName(LONG)).toEqual(['Sample Screen Recording 2026-12-17 at ', '4.14.52 PM.mov'])
    expect(splitFileName('Sample notes.txt')).toEqual(['Sample notes.txt', ''])
    expect(splitFileName('Sample report without a type at all')).toEqual(['Sample report without a t', 'ype at all'])
  })

  it('guard: the start truncates, the end never does, and the whole name stays in the label and title', () => {
    const view = render(<ThreadAttachmentChip name={LONG} title={`/sample/${LONG}`} onRemove={() => undefined} />)
    const chip = view.container.querySelector('[data-zen-attachment]') as HTMLElement
    const start = chip.querySelector('[data-file-name-start]') as HTMLElement
    const end = chip.querySelector('[data-file-name-end]') as HTMLElement
    expect(start.className).toContain('text-ellipsis')
    expect(start.className).toContain('min-w-0')
    expect(end.className).toContain('flex-none')
    expect(end.textContent).toBe('4.14.52 PM.mov')
    expect(start.style.whiteSpace).toBe('pre')
    expect(chip.querySelector('[data-file-name]')?.textContent).toBe(LONG)
    expect(chip.querySelector(`[aria-label="Remove ${LONG}"]`)).toBeTruthy()
  })

  it('guard: a picture chip (its name is the preview button) cuts the same way', () => {
    const view = render(<ThreadAttachmentChip name={LONG} onOpen={() => undefined} onRemove={() => undefined} />)
    const open = view.container.querySelector(`[aria-label="View ${LONG}"]`) as HTMLElement
    expect(open.querySelector('[data-file-name-end]')?.textContent).toBe('4.14.52 PM.mov')
  })
})

describe('guard: 3. a narrow reply bar keeps the name', () => {
  const target = { id: 'm1', seq: 1, from: 'sample-agent', addr: 'sample-agent', text: 'Sample: the build finished.', part: false }

  it('guard: "Replying to" is its own part, before the whole name; the accessible name stays whole', () => {
    const view = render(<ThreadReplyBar target={target} onCancel={() => undefined} />)
    const who = view.container.querySelector('[data-reply-chip-who]') as HTMLElement
    expect(who.querySelector('[data-reply-chip-lead]')?.textContent).toBe('Replying to ')
    expect(who.querySelector('[data-reply-chip-name]')?.textContent).toBe('sample-agent')
    expect(who.textContent).toBe('Replying to sample-agent')
    const bar = view.container.querySelector('[data-thread-reply-bar]') as HTMLElement
    expect(bar.getAttribute('aria-label')).toBe('Replying to sample-agent: Sample: the build finished.')
  })

  it('guard: the row is a container; at its short width "Replying to" goes, the arrow says it alone', () => {
    expect(THREAD_REPLY_BAR_CSS).toContain('[data-thread-reply-row] { container-type: inline-size; }')
    expect(THREAD_REPLY_BAR_CSS).toContain(`@container (max-width: ${THREAD_REPLY_BAR_SHORT_PX}px) { [data-thread-reply-bar] [data-reply-chip-lead] { display: none; } }`)
  })

  it('guard: the quote gives way first and the name last; no cap that cuts the name early', () => {
    const rule = (sel: string): string => THREAD_REPLY_BAR_CSS.split('\n').find((l) => l.startsWith(`[data-thread-reply-bar] ${sel} {`)) ?? ''
    expect(rule('[data-reply-chip-text]')).toContain('flex: 1 1 0;')
    expect(rule('[data-reply-chip-who]')).toContain('flex: 0 1 auto;')
    expect(rule('[data-reply-chip-who]')).not.toContain('max-width')
    expect(rule('[data-reply-chip-name]')).toContain('text-overflow: ellipsis;')
    // A quote with no room leaves no lone "…" and no colon after the name.
    expect(THREAD_REPLY_BAR_CSS).toContain('[data-thread-reply-bar][data-reply-quote-empty] [data-reply-chip-who]::after { content: none; }')
  })
})

describe('guard: 4. one hierarchy on the box', () => {
  it("guard: the strip's words read the chips' small type in the desktop Thread", () => {
    const t0 = Date.now()
    const turn = coerceThreadTurn(
      { turnId: 'sample', startedAt: t0 - 8000, state: 'working', phase: 'thinking', line: null, subagents: 0, background: 0, end: null, rev: 1, serverNow: t0 },
      t0,
    )
    const view = render(<ZenActivityDrawer turn={turn} />)
    const step = view.container.querySelector('[data-zen-drawer-step]') as HTMLElement
    const clock = view.container.querySelector('[data-zen-drawer-clock]') as HTMLElement
    expect(step.style.fontSize).toBe('var(--zen-drawer-type, 13px)')
    expect(clock.style.fontSize).toBe('var(--zen-drawer-type, 12px)')
    expect(TOKENS['--zen-drawer-type']).toBe('var(--zen-type-sm)')
    const chip = render(<ThreadAttachmentChip name="Sample.txt" onRemove={() => undefined} />).container.querySelector('[data-zen-attachment]') as HTMLElement
    expect(chip.style.fontSize).toBe('var(--zen-type-sm, 0.8em)')
  })

  it("guard: a file's × and the reply's × are one size, one ink, a 24px hit area", () => {
    expect(TOKENS['--zen-remove-box']).toBe('24px')
    expect(TOKENS['--zen-remove-type']).toBe('var(--type-lg)')
    expect(TOKENS['--zen-remove-ink']).toBe('var(--color-text-secondary)')
    const x = render(<ThreadAttachmentChip name="Sample.txt" onRemove={() => undefined} />).container.querySelector('[data-zen-attachment-remove]') as HTMLElement
    expect([x.style.width, x.style.height, x.style.fontSize, x.style.color]).toEqual([
      'var(--zen-remove-box, 18px)',
      'var(--zen-remove-box, 18px)',
      'var(--zen-remove-type, 1em)',
      'var(--zen-remove-ink, var(--zen-text-muted))',
    ])
    const cancel = THREAD_REPLY_BAR_CSS.split('\n').find((l) => l.startsWith('[data-thread-reply-bar] [data-reply-cancel] {')) ?? ''
    for (const v of ['width: var(--zen-remove-box', 'height: var(--zen-remove-box', 'font-size: var(--zen-remove-type', 'color: var(--zen-remove-ink', 'border-radius: var(--zen-control-radius', 'font-weight: 400']) {
      expect(cancel, v).toContain(v)
    }
  })

  it("guard: in Glass the reply bar takes the chips' and the strip's edge, and no shadow of its own", () => {
    const glass = THREAD_REPLY_BAR_CSS.split('\n').find((l) => l.startsWith('html[data-style="glass"] [data-k2-thread-zen] [data-thread-reply-bar] {')) ?? ''
    expect(glass).toContain('border: 1px solid var(--zen-border);')
    expect(glass).not.toContain('--zen-control-edge')
    expect(glass).not.toContain('--tile-shadow')
  })
})
