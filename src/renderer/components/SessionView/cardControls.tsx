// The Thread cards' shared controls: the `--thread-card-*` tokens, the card
// button (ChoiceCard's chip, side by side) and the one-line field. The
// permission card's Deny box and a card's Dismiss line use these, so every
// inline step on a card has the same field and buttons, sized to the card,
// in both themes (chamfered in K2's square Style, the control radius
// elsewhere: a pill in Glass).
//
// Words on a card read at 4.5:1 in every look: the primary button is the
// accent's fill under its own label colour (as the Settings accent button),
// a link is the accent's text colour, and a warning or OK tag uses the
// Style's text grade of that colour, never the bright status dot colour.
// Each falls back to the older token, so a Garden that sets none of these
// keeps its own look.

import type { ComponentProps, CSSProperties, JSX, ReactNode } from 'react'
import { Eye, EyeOff } from 'lucide-react'
import { CHAMFER_CUT, chamferCutFor, chamferVars } from '@/components/Thread/chamfer'
import { Tag, type TagTone } from '@/components/ui'

export const CARD_EDGE = 'var(--thread-card-border,var(--color-border))'
export const CARD_ACCENT = 'var(--thread-card-accent,var(--color-accent))'
export const CARD_FILL = 'var(--thread-card-bg,var(--color-bg))'
export const CARD_TEXT = 'var(--thread-card-text,var(--color-text-primary))'
export const CARD_TEXT2 = 'var(--thread-card-text-secondary,var(--color-text-secondary))'
export const CARD_MUTED = 'var(--thread-card-muted,var(--color-text-muted))'
export const CARD_DANGER = 'var(--zen-danger,var(--color-status-error))'
export const CARD_RADIUS = 'rounded-[var(--thread-card-radius,0px)]'
/** The primary button's fill, and its label (4.5:1 on it). */
export const CARD_ACCENT_FILL = 'var(--thread-card-accent-fill,var(--thread-card-accent,var(--color-accent)))'
export const CARD_ACCENT_FILL_HOVER = `var(--thread-card-accent-fill-hover,${CARD_ACCENT_FILL})`
export const CARD_ON_ACCENT = 'var(--thread-card-on-accent,var(--color-on-accent))'
/** A link's words ("Open in Settings"). */
export const CARD_LINK = `var(--thread-card-link,${CARD_ACCENT})`
/** Words in the warning, OK and error colours. */
export const CARD_WARN_TEXT = 'var(--thread-card-warn-text,var(--zen-needs-you,var(--color-status-warn-text)))'
export const CARD_OK_TEXT = 'var(--thread-card-ok-text,var(--zen-ok,var(--color-status-ok)))'
export const CARD_DANGER_TEXT = `var(--zen-danger-text,${CARD_DANGER})`
/** A control's edge (a field, an outlined button): 3:1 on the card, as the
 *  Settings fields' edge. */
export const CARD_CONTROL_EDGE = `var(--thread-card-control-edge,${CARD_EDGE})`
/** A field's placeholder: the muted words, 4.5:1 on the card. */
export const CARD_PLACEHOLDER_CLASS = 'placeholder:text-[var(--thread-card-muted,var(--color-text-muted))]'
/** The strong danger fill (as the confirm dialog's destructive button) and its label. */
export const CARD_DANGER_FILL = `var(--thread-card-danger-fill,${CARD_DANGER})`
export const CARD_ON_DANGER = 'var(--thread-card-on-danger,var(--color-on-danger))'
/** A control's corner: a button, a field or a tag. The class is written out
 *  in full so Tailwind finds it; the value is for an inline style that must
 *  beat a shared class (keep the two the same). */
export const CARD_CONTROL_RADIUS = 'rounded-[var(--thread-card-control-radius,var(--thread-card-radius,var(--radius-field)))]'
/** A field box whose input is disabled: dimmed like a disabled button. */
export const CARD_FIELD_DISABLED = 'has-[:disabled]:opacity-50'
export const CARD_CONTROL_CORNER = 'var(--thread-card-control-radius,var(--thread-card-radius,var(--radius-field)))'

/** A card's one-line field: cut corners in the square Style (the box draws
 *  the edge, which turns the accent while the field has focus), the
 *  control's corner elsewhere. `end` sits inside the box, after the words
 *  (a secret field's show/hide). A `ref` reaches the input. Disabled (its
 *  own prop or a disabled fieldset around it), the box dims as a disabled
 *  card button does. */
export function CardField({ testId, className, end, ...input }: ComponentProps<'input'> & { testId?: string; end?: ReactNode }): JSX.Element {
  return (
    <div
      data-chamfer=""
      data-card-field=""
      style={{ ...chamferVars({ cut: chamferCutFor(24), fill: CARD_FILL, edge: CARD_CONTROL_EDGE, border: 1 }), borderColor: CARD_CONTROL_EDGE }}
      className={`box-border w-full min-w-0 border focus-within:!border-[var(--thread-card-accent,var(--color-accent))] ${CARD_FIELD_DISABLED} ${CARD_CONTROL_RADIUS} ${end ? 'flex items-center' : ''} ${className ?? ''}`}
    >
      <input
        data-testid={testId}
        {...input}
        className={`block w-full min-w-0 box-border bg-transparent border-0 px-2.5 py-1 text-[11px] outline-none disabled:cursor-not-allowed ${CARD_PLACEHOLDER_CLASS}`}
        style={{ color: CARD_TEXT, ...input.style }}
      />
      {end}
    </div>
  )
}

/** Show or hide a masked field's words: an eye at the end of a CardField. */
export function CardRevealButton({ shown, onToggle, testId, disabled }: { shown: boolean; onToggle: () => void; testId: string; disabled?: boolean }): JSX.Element {
  const Icon = shown ? EyeOff : Eye
  return (
    <button
      type="button"
      data-testid={testId}
      aria-label="Show what you typed"
      aria-pressed={shown}
      disabled={disabled}
      onClick={onToggle}
      className={`${CARD_CONTROL_RADIUS} flex flex-shrink-0 items-center self-stretch border-0 bg-transparent px-2 cursor-pointer text-[var(--thread-card-muted,var(--color-text-muted))] transition-colors enabled:hover:text-[var(--thread-card-text,var(--color-text-primary))] disabled:cursor-not-allowed disabled:opacity-50`}
    >
      <Icon size={12} aria-hidden="true" focusable="false" />
    </button>
  )
}

/** A card's box: the card fill and edge, chamfered in the square Style. */
export function CardFrame({
  testId,
  label,
  attrs,
  edge = CARD_EDGE,
  style,
  children,
}: {
  testId: string
  label: string
  attrs?: Record<string, string | undefined>
  /** The edge colour (a warning turns it the danger colour). */
  edge?: string
  style?: CSSProperties
  children: ReactNode
}): JSX.Element {
  return (
    <div
      role="group"
      aria-label={label}
      data-testid={testId}
      data-chamfer=""
      {...attrs}
      style={{ ...chamferVars({ cut: CHAMFER_CUT.surface, fill: CARD_FILL, edge, border: 1 }), ...(edge === CARD_EDGE ? {} : { borderColor: edge }), ...style }}
      className={`mt-1 w-full box-border flex flex-col gap-1.5 ${CARD_RADIUS} border border-[var(--thread-card-border,var(--color-border))] bg-[var(--thread-card-bg,var(--color-bg))] px-2 py-1.5 text-[11px]`}
    >
      {children}
    </div>
  )
}

/** A card's 10px muted line. */
export function CardMuted({ children, testId, style }: { children: ReactNode; testId?: string; style?: CSSProperties }): JSX.Element {
  return (
    <div data-testid={testId} className="text-[10px]" style={{ color: CARD_MUTED, ...style }}>
      {children}
    </div>
  )
}

/** The card's kind, first in its header ("Permission", "Secret"). */
export function CardKind({ children }: { children: ReactNode }): JSX.Element {
  return (
    <span className="text-[10px] font-semibold uppercase tracking-wide" style={{ color: CARD_MUTED }}>
      {children}
    </span>
  )
}

/** A tag or chip's box: the control's corner (cut in the square Style). */
export function chipBox(edge: string): CSSProperties {
  return { ...chamferVars({ cut: chamferCutFor(18), fill: CARD_FILL, edge, border: 1 }), border: `1px solid ${edge}` }
}

/** A tag in the card's header, as the shared Tag (as written): its ink and
 *  edge from the card's tokens (a Garden's palette too), its corner the card
 *  controls' (cut in the square Style by the Thread's chamfer), so every tag
 *  in a header has one height, size, padding and centre. */
export function CardTag({ tone, ink, testId, direction, children }: { tone: TagTone; ink: string; testId: string; direction?: string; children: ReactNode }): JSX.Element {
  const edge = `color-mix(in srgb, ${ink} 45%, ${CARD_FILL})`
  const tokens = { '--k2-tag-ink': ink, '--k2-tag-edge': edge, borderRadius: CARD_CONTROL_CORNER }
  return (
    <Tag
      tone={tone}
      data-case="as-written"
      data-testid={testId}
      data-direction={direction}
      data-chamfer=""
      style={{ ...chipBox(edge), ...tokens } as CSSProperties}
    >
      {children}
    </Tag>
  )
}

/** A word tag in a card's header ("Admin", "Sample card"): neutral, so the
 *  word says it and never colour alone. */
export function CardWordTag({ label, testId }: { label: string; testId: string }): JSX.Element {
  return (
    <CardTag tone="neutral" ink={CARD_TEXT2} testId={testId}>
      {label}
    </CardTag>
  )
}

/** A card button, side by side. `primary` is the accent's fill with its own
 *  label colour, as the Settings accent button; `danger` the strong danger
 *  fill with its own label, as the confirm dialog's destructive button; any
 *  other is outlined, as the Settings quiet button. */
export function CardButton({
  label,
  testId,
  onClick,
  primary = false,
  danger = false,
  disabled = false,
  chosen = false,
  type = 'button',
}: {
  label: string
  testId: string
  onClick?: () => void
  primary?: boolean
  danger?: boolean
  disabled?: boolean
  /** The person's pick, shown before the daemon confirms it (0.46.20):
   *  marked, and not dimmed while the card's buttons wait. */
  chosen?: boolean
  type?: 'button' | 'submit'
}): JSX.Element {
  const edge = primary ? CARD_ACCENT_FILL : danger ? CARD_DANGER_FILL : CARD_CONTROL_EDGE
  // The square Style draws the fill on a layer over the edge, so every fill
  // here is opaque: an outlined button takes the card's own fill.
  const fill = primary ? CARD_ACCENT_FILL : danger ? CARD_DANGER_FILL : CARD_FILL
  return (
    <button
      type={type}
      data-testid={testId}
      data-label={label}
      data-chamfer=""
      data-card-primary={primary ? '' : undefined}
      data-card-danger={danger && !primary ? '' : undefined}
      data-chosen={chosen ? '' : undefined}
      aria-pressed={chosen ? true : undefined}
      disabled={disabled}
      onClick={onClick}
      style={{ ...chamferVars({ cut: chamferCutFor(24), fill, edge, border: 1 }), borderColor: edge, background: fill, color: primary ? CARD_ON_ACCENT : danger ? CARD_ON_DANGER : CARD_TEXT2 }}
      className={`${CARD_CONTROL_RADIUS} border px-2.5 py-1 text-[11px] font-medium whitespace-nowrap transition-colors cursor-pointer disabled:cursor-not-allowed ${chosen ? 'outline outline-1 outline-offset-1 outline-[var(--thread-card-accent,var(--color-accent))]' : 'disabled:opacity-50'} ${
        primary
          ? 'hover:enabled:!bg-[var(--thread-card-accent-fill-hover,var(--thread-card-accent-fill,var(--thread-card-accent,var(--color-accent))))]'
          : danger
            ? ''
            : 'hover:text-[var(--thread-card-text,var(--color-text-primary))]'
      }`}
    >
      {label}
    </button>
  )
}
