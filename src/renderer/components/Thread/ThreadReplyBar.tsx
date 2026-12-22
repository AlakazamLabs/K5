// The desktop Thread's reply bar: what the next send replies to, standing
// on the message box (the old reply
// object floated above the activity ear, wider than it
// and completely transparent).
//
// - Where: a row of the message bar, on the ear's own edges
//   (THREAD_EAR_INSET_PX in from the box, as the activity bar, the stash and
//   the attachment chips: threadEarRowStyle),
//   THREAD_REPLY_BAR_GAP over the ear (the Jump to bottom pill's gap). In the
//   bar's flow, so it comes down with the ear when the ear slides away, and
//   the pill floats over it (threadDock counts the bar's rows).
// - What: "Replying to <name>" (or "…part of…"), the quoted message's first
//   line in whole words (a tail that doesn't fit goes as a whole phrase,
//   then "…"), and ×. × or Esc cancels (Esc from the box: TerminalComposeBar).
//   Short of room, the quote gives way first (to nothing, never a lone
//   "…"), then "Replying to" (the arrow alone, a container query on the
//   row), and the sender's name last. The accessible name stays whole.
// - ×: the file chips' × (the --zen-remove-* tokens): one size, one ink,
//   a 24px hit area, the control's corner.
// - Glass: the message box's own material (the same glass as the box under
//   it, and the box's text colour): the tile fill and
//   sheen, the chips' and the strip's edge (the soft tile edge in dark
//   Glass), no shadow of its own, and the words in the activity strip's main-line
//   colour (the same colour as "Working…" / "Thinking…" in the strip on the
//   box, in every look; the strip's step line reads --zen-text).
//   Opaque, so the words read the same over any message.
//   The pill's size and type stay.
// - Terminal: a solid raised surface, the control edge, cut corners.
//
// Home's DMs and channels use this bar too (ThreadChatComposer's `chips`).
// A Garden's box (ZenCompose) keeps ThreadReplyChip.

import { SharedStyle } from '@/components/ui/SharedStyle'
import type { CSSProperties, JSX } from 'react'
import { threadReplyFirstLine, threadReplyQuote, type ThreadReplyTarget } from '@/lib/thread-reply'
import { ReplyGlyph } from './ThreadMessageMenu'
import { CHAMFER_CUT, chamferVars } from './chamfer'
import { useFittedLine } from './replyFit'
import { ZEN_TILE_RAISED_PROPS } from '@/lib/zen/zen-materials'
import { useTip } from '@/lib/tip'

import { THREAD_REPLY_BAR_GAP, threadEarRowStyle } from './threadEar'

// The ear's inset and the gap live in threadEar (the attachment chips'
// row shares them); kept importable from here.
export { THREAD_EAR_INSET_PX, THREAD_REPLY_BAR_GAP } from './threadEar'

const B = '[data-thread-reply-bar]'
const ROW = '[data-thread-reply-row]'
/** At this row width (px) and under, "Replying to" goes and the arrow says
 *  it alone: the sender's name is the last thing the bar cuts. */
export const THREAD_REPLY_BAR_SHORT_PX = 320
const GLASS = 'html[data-style="glass"] [data-k2-thread-zen]'
const GLASS_DARK = 'html[data-style="glass"]:not([data-scheme="light"]) [data-k2-thread-zen]'
const RING = 'var(--zen-focus-ring, var(--zen-accent))'

/** The bar's rules. Terminal paints through its chamfer layers; Glass takes
 *  the message box's tile (fill, edge, sheen, text) at the pill's size. */
export const THREAD_REPLY_BAR_CSS = `
${B} { display: flex; align-items: center; gap: 6px; min-width: 0; min-height: 28px; box-sizing: border-box; margin: 0; padding: 0 4px 0 10px; background: var(--zen-surface-raised); border: 1px solid var(--zen-control-edge, var(--zen-border)); border-radius: var(--zen-pill-radius, 999px); color: var(--zen-text); font-size: var(--zen-type-sm, 0.8em); line-height: 16px; white-space: nowrap; }
${ROW} { container-type: inline-size; }
${B} [data-reply-chip-who] { display: flex; flex: 0 1 auto; min-width: 0; overflow: hidden; font-weight: 600; color: inherit; }
${B} [data-reply-chip-lead] { flex: none; white-space: pre; }
${B} [data-reply-chip-name] { min-width: 0; overflow: hidden; text-overflow: ellipsis; }
${B} [data-reply-chip-who]::after { content: ":"; flex: none; }
${B}[data-reply-quote-empty] [data-reply-chip-who]::after { content: none; }
${B} [data-reply-chip-text] { flex: 1 1 0; min-width: 0; overflow: hidden; color: inherit; }
@container (max-width: ${THREAD_REPLY_BAR_SHORT_PX}px) { ${B} [data-reply-chip-lead] { display: none; } }
${B} [data-reply-cancel] { display: inline-flex; flex: none; align-items: center; justify-content: center; width: var(--zen-remove-box, 24px); height: var(--zen-remove-box, 24px); margin: 0; padding: 0; border: none; border-radius: var(--zen-control-radius, 999px); background: transparent; color: var(--zen-remove-ink, currentColor); font: inherit; font-size: var(--zen-remove-type, 15px); font-weight: 400; line-height: 1; cursor: pointer; }
${B} [data-reply-cancel]:hover { background: color-mix(in srgb, currentColor 14%, transparent); }
${B} [data-reply-cancel]:focus-visible { outline: 2px solid ${RING}; outline-offset: 1px; }
${GLASS} ${B} { min-height: var(--k2-jump-h); padding: 0 4px 0 var(--k2-jump-pad); color: var(--zen-text); font-size: var(--k2-jump-type); font-weight: 400; background: var(--tile-fill) !important; --ch-fill: var(--tile-fill) !important; border: 1px solid var(--zen-border); box-shadow: var(--tile-sheen); }
${GLASS_DARK} ${B} { border-color: var(--tile-edge); }
`

// The quote line fits its slot in whole words (replyFit).
export { fitReplyWords } from './replyFit'

export function ThreadReplyBar({ target, onCancel }: { target: ThreadReplyTarget; onCancel: () => void }): JSX.Element {
  const tip = useTip()
  const line = threadReplyFirstLine(threadReplyQuote(target))
  const lead = target.part ? 'Replying to part of' : 'Replying to'
  const who = `${lead} ${target.from}`
  const fitted = useFittedLine(line)
  // Not even the quote's first word fits: no quote (and no colon) rather
  // than a lone "…" after the name.
  const quoteEmpty = fitted.text === '…'
  const style = chamferVars({
    cut: CHAMFER_CUT.button,
    fill: 'var(--zen-surface-raised)',
    edge: 'var(--zen-control-edge, var(--zen-border))',
    border: 1,
  }) as CSSProperties
  return (
    <div data-thread-reply-row="" style={threadEarRowStyle(THREAD_REPLY_BAR_GAP)}>
      <SharedStyle attr="data-thread-reply-bar-styles" css={THREAD_REPLY_BAR_CSS} />
      <div
        data-testid="thread-reply-chip"
        data-zen-reply-chip=""
        data-thread-reply-bar=""
        data-reply-part={target.part ? '' : undefined}
        data-reply-quote-empty={quoteEmpty ? '' : undefined}
        {...ZEN_TILE_RAISED_PROPS}
        data-chamfer=""
        role="note"
        aria-label={`${who}: ${line}`}
        title={tip(`${who}: ${line}\nEsc cancels.`)}
        style={style}
        onKeyDown={(e) => {
          if (e.key !== 'Escape' || e.nativeEvent.isComposing) return
          e.preventDefault()
          e.stopPropagation()
          onCancel()
        }}
      >
        <ReplyGlyph size={14} />
        <span data-reply-chip-who="">
          <span data-reply-chip-lead="">{`${lead} `}</span>
          <span data-reply-chip-name="">{target.from}</span>
        </span>
        <span data-reply-chip-text="" ref={fitted.ref}>
          {quoteEmpty ? '' : fitted.text}
        </span>
        <button
          type="button"
          aria-label="Cancel the reply"
          title={tip('Cancel the reply (Esc)')}
          data-testid="thread-reply-cancel"
          data-reply-cancel=""
          onClick={(e) => {
            e.stopPropagation()
            onCancel()
          }}
        >
          ×
        </button>
      </div>
    </div>
  )
}
