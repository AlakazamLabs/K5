// @vitest-environment jsdom
// The rows that stand on the desktop Thread's message box share the ear's
// edges: the reply bar and the attachment chips start and end at the same
// inset, so a file waiting to ride a message never starts further left, or
// runs wider, than the reply bar and the activity strip over the box.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))

import { THREAD_EAR_INSET_PX, threadEarRowStyle } from './threadEar'
import { ThreadReplyBar } from './ThreadReplyBar'
import { THREAD_ATTACHMENT_CHIP_MAX, ThreadAttachmentChip, ThreadAttachmentChips } from './ThreadZenKit'

const dir = dirname(fileURLToPath(import.meta.url))
const src = (rel: string): string => readFileSync(join(dir, rel), 'utf8')

const LONG = 'Sample recording of a long session with a very long file name that cannot fit.mov'

afterEach(cleanup)

function mountBoth(): { reply: HTMLElement; chips: HTMLElement; view: ReturnType<typeof render> } {
  const view = render(
    <div data-compose-bar="">
      <ThreadReplyBar
        target={{ id: 'm1', seq: 1, from: 'sample', addr: 'sample', text: 'Sample reply line', part: false }}
        onCancel={() => undefined}
      />
      <ThreadAttachmentChips>
        <ThreadAttachmentChip name={LONG} onRemove={() => undefined} />
        <ThreadAttachmentChip name="Sample notes.txt" onRemove={() => undefined} />
      </ThreadAttachmentChips>
    </div>,
  )
  return {
    view,
    reply: view.container.querySelector('[data-thread-reply-row]') as HTMLElement,
    chips: view.container.querySelector('[data-zen-attachments]') as HTMLElement,
  }
}

describe('guard: the attachment chips stand on the ear, as the reply bar', () => {
  it('guard: the chips row has the reply row\'s left and right inset', () => {
    const { reply, chips } = mountBoth()
    expect(THREAD_EAR_INSET_PX).toBe(14)
    for (const row of [reply, chips]) {
      expect(row.style.marginLeft).toBe(`${THREAD_EAR_INSET_PX}px`)
      expect(row.style.marginRight).toBe(`${THREAD_EAR_INSET_PX}px`)
      expect(row.style.minWidth).toBe('0px')
    }
    expect(chips.style.marginLeft).toBe(reply.style.marginLeft)
    expect(chips.style.marginRight).toBe(reply.style.marginRight)
    expect(chips.hasAttribute('data-zen-attachments-ear')).toBe(true)
  })

  it('guard: one shared row style, not a second copy of the inset', () => {
    expect(threadEarRowStyle(6)).toEqual({ margin: `0 ${THREAD_EAR_INSET_PX}px 6px`, minWidth: 0 })
    // The reply row, the chips row and the activity strip's row take their
    // sides from threadEarRowStyle; none spells the inset out again.
    expect(src('ThreadReplyBar.tsx')).toMatch(/data-thread-reply-row="" style=\{threadEarRowStyle\(/)
    expect(src('ThreadZenKit.tsx')).toMatch(/threadEarRowStyle\(THREAD_ATTACHMENT_ROW_GAP\)/)
    const bar = src('../Terminal/TerminalComposeBar.tsx')
    expect(bar).toMatch(/data-zen-stash-row="" [^>]*style=\{threadEarRowStyle\(-1\)\}/)
    expect(bar).not.toMatch(/THREAD_EAR_INSET_PX/)
  })

  it('guard: a chip never runs past its row, a long name truncates, and its × is a focusable button', () => {
    const { chips } = mountBoth()
    const chip = chips.querySelector(`[data-zen-attachment="${LONG}"]`) as HTMLElement
    expect(THREAD_ATTACHMENT_CHIP_MAX).toBe('min(16rem, 100%)')
    expect(chip.style.maxWidth).toBe(THREAD_ATTACHMENT_CHIP_MAX)
    expect(chip.querySelector('[data-file-name]')?.textContent).toBe(LONG)
    expect(chip.querySelector('[data-file-name-start]')?.className).toContain('text-ellipsis')
    const x = chip.querySelector(`[aria-label="Remove ${LONG}"]`) as HTMLButtonElement
    expect(x.tagName).toBe('BUTTON')
    expect(x.tabIndex).toBe(0)
    x.focus()
    expect(document.activeElement).toBe(x)
  })

  it('guard: every desktop box keeps the ear; only a Garden\'s own box opts out', () => {
    for (const rel of ['../Terminal/TerminalComposeBar.tsx', '../HomeChat/HomeChatComposeFiles.tsx', '../Feedback/TicketComposeFiles.tsx']) {
      const text = src(rel)
      expect(text, rel).toMatch(/<ThreadAttachmentChips\b/)
      expect(text, rel).not.toMatch(/<ThreadAttachmentChips[^>]*ear=\{false\}/)
    }
    const view = render(
      <ThreadAttachmentChips ear={false}>
        <ThreadAttachmentChip name="Sample.txt" onRemove={() => undefined} />
      </ThreadAttachmentChips>,
    )
    const row = view.container.querySelector('[data-zen-attachments]') as HTMLElement
    expect(row.style.marginLeft).toBe('')
    expect(row.hasAttribute('data-zen-attachments-ear')).toBe(false)
  })
})
