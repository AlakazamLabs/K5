import { useState, useRef, useEffect, useCallback } from 'react'
import { floatMaterial, MENU_LIST, MENU_ROW } from '@/components/ui/float-material'
import { useAnchoredMenu } from '@/hooks/useAnchoredMenu'
import type { Tip } from '@/lib/tip'
import { PickerOptionLabel, PickerTriggerLabel } from './picker-label'

interface FocusGroupOption {
  id: string | null
  name: string
  color?: string | null
  /** Agents the nav lists under this pick, shown right after the name. */
  count?: number
}

interface FocusGroupDropdownProps {
  options: FocusGroupOption[]
  value: string | null
  onChange: (id: string | null) => void
  /** The button's count when it differs from the shown option's (no group
   *  picked yet: the button names the first group, the nav lists all). */
  triggerCount?: number
  /** Extra attributes on the open menu (it is portalled, so a host styles it
   *  by these, not by its place under the trigger). */
  menuAttributes?: Record<`data-${string}`, string>
  /** In a row of the tab strip's height (the Agents nav's top row): the
   *  shorter trigger, so it clears the row's edges. Glass sets the pill's
   *  own height, so this only changes Terminal. */
  fitRow?: boolean
  /** A 32px trigger with an edge, a group glyph in the group's colour and
   *  its initial (Desktop mode's collapsed rail), so it never reads as one
   *  more agent; the menu then opens at its own width. */
  compact?: boolean
  /** Terminal's cut on the full trigger (Desktop mode's sidebar foot, beside
   *  the bar's cut server picker). Off, the trigger is today's. */
  cut?: boolean
  /** The full trigger's tip and accessible name say the group and what its
   *  count counts ("Studio work, 7 agents"; Desktop mode's sidebar foot).
   *  Off, the trigger is today's. */
  named?: boolean
  /** With `named`: the hover-tip reader of the nav that names the trigger
   *  (its own `useTip()`), so a trigger that isn't named reads no setting
   *  and subscribes to nothing. */
  tip?: Tip
}

/** No hover tip: an unnamed trigger has none. */
const noTip: Tip = () => undefined

export default function FocusGroupDropdown({
  options,
  value,
  onChange,
  triggerCount,
  menuAttributes,
  fitRow = false,
  compact = false,
  cut = false,
  named = false,
  tip = noTip,
}: FocusGroupDropdownProps): React.JSX.Element {
  const [isOpen, setIsOpen] = useState(false)
  const [search, setSearch] = useState('')
  const inputRef = useRef<HTMLInputElement>(null)
  const [highlightIndex, setHighlightIndex] = useState(0)

  const allOptions: FocusGroupOption[] = options

  const filtered = search
    ? allOptions.filter((o) => o.name.toLowerCase().includes(search.toLowerCase()))
    : allOptions

  const selected = allOptions.find((o) => o.id === value) ?? allOptions[0] ?? { id: null, name: 'Focus Groups' }
  // Compact, the name isn't drawn (only its initial), so the tip carries it
  // whatever the setting, as a cut-off name's does.
  const compactName = `Focus group: ${selected.name}`
  const compactCount = triggerCount ?? selected.count
  const countWords = compactCount !== undefined ? `${compactCount} ${compactCount === 1 ? 'agent' : 'agents'}` : ''
  // Named: the group and what its count counts ("Client work: 5 agents").
  const namedLabel = named ? [selected.name, countWords].filter(Boolean).join(': ') : undefined

  // The menu is portalled and fixed to the trigger, so no clipping
  // ancestor (a sidebar scroller, a Zen card) cuts it off. It closes on an
  // outside click or Escape.
  const menu = useAnchoredMenu<HTMLDivElement>({
    open: isOpen,
    onClose: () => {
      setIsOpen(false)
      setSearch('')
    },
    ...(compact ? { width: 'min' as const, minWidth: 200, prefer: 'up' as const } : {}),
  })

  // Focus input when opening
  useEffect(() => {
    if (isOpen && inputRef.current) {
      inputRef.current.focus()
    }
  }, [isOpen])

  // Reset highlight when search changes
  useEffect(() => {
    setHighlightIndex(0)
  }, [search])

  const handleSelect = useCallback((id: string | null) => {
    onChange(id)
    setIsOpen(false)
    setSearch('')
  }, [onChange])

  const handleKeyDown = useCallback((e: React.KeyboardEvent) => {
    if (e.key === 'Escape') {
      e.preventDefault()
      setIsOpen(false)
      setSearch('')
    } else if (e.key === 'ArrowDown') {
      e.preventDefault()
      setHighlightIndex((prev) => Math.min(prev + 1, filtered.length - 1))
    } else if (e.key === 'ArrowUp') {
      e.preventDefault()
      setHighlightIndex((prev) => Math.max(prev - 1, 0))
    } else if (e.key === 'Enter') {
      e.preventDefault()
      if (filtered[highlightIndex]) {
        handleSelect(filtered[highlightIndex].id)
      }
    }
  }, [filtered, highlightIndex, handleSelect])

  return (
    <div ref={menu.anchorRef} className="relative no-drag">
      {/* Trigger button: compact (a rail's square), or today's full row */}
      {compact ? (
        <button
          type="button"
          data-focus-group-trigger=""
          data-focus-group-compact=""
          data-k2-chamfer="control"
          data-material="frost"
          data-frost-shape="round"
          data-nav-control=""
          aria-haspopup="listbox"
          aria-expanded={isOpen}
          aria-label={[compactName, countWords].filter(Boolean).join(', ')}
          title={compactName}
          onClick={() => setIsOpen(!isOpen)}
          className="flex h-8 w-8 flex-shrink-0 items-center justify-center gap-[3px] border border-[var(--color-border)] text-[11px] font-semibold text-[var(--color-text-secondary)] hover:bg-[var(--color-wash-1)] hover:text-[var(--color-text-primary)] transition-colors cursor-pointer"
        >
          <GroupGlyph color={selected.color} />
          <span aria-hidden="true">{selected.name.charAt(0).toUpperCase()}</span>
        </button>
      ) : (
        <button
          type="button"
          data-focus-group-trigger=""
          data-material="frost"
          data-frost-shape="pill"
          data-nav-picker=""
          data-k2-chamfer={cut ? 'control' : undefined}
          aria-haspopup="listbox"
          aria-expanded={isOpen}
          aria-label={namedLabel}
          title={tip(namedLabel)}
          onClick={() => setIsOpen(!isOpen)}
          className={`w-full flex items-center gap-2 px-2 ${fitRow ? 'py-1' : 'py-1.5'} text-left bg-[var(--color-bg)] border border-[var(--color-border)] hover:border-[var(--color-text-muted)] transition-colors cursor-pointer`}
        >
          {selected.color && (
            <span className="w-2 h-2 flex-shrink-0" style={{ backgroundColor: selected.color }} />
          )}
          <PickerTriggerLabel name={selected.name} count={triggerCount ?? selected.count} cut={cut} />
          <svg
            className={`w-3 h-3 text-[var(--color-text-muted)] flex-shrink-0 transition-transform ${isOpen ? 'rotate-180' : ''}`}
            fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}
          >
            <path strokeLinecap="round" strokeLinejoin="round" d="M19 9l-7 7-7-7" />
          </svg>
        </button>
      )}

      {/* Dropdown panel */}
      {isOpen && menu.portal(
        <div
          ref={menu.menuRef}
          style={menu.style}
          data-focus-group-menu=""
          data-placement={menu.placement}
          {...menuAttributes}
          {...floatMaterial('menu')} className="no-drag bg-[var(--color-bg)] border border-[var(--color-border)] shadow-xl"
        >
          {/* Search input */}
          <div className="p-1.5 border-b border-[var(--color-border)]">
            <input
              ref={inputRef}
              type="text"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              onKeyDown={handleKeyDown}
              placeholder="Search groups..."
              className="w-full px-2 py-1 text-[11px] bg-[var(--color-bg)] border border-[var(--color-border)] text-[var(--color-text-primary)] placeholder:text-[var(--color-text-muted)] outline-none focus:border-[var(--color-accent)]"
            />
          </div>

          {/* Options list */}
          <div className="max-h-48 overflow-y-auto" {...MENU_LIST}>
            {filtered.length === 0 ? (
              <div className="px-3 py-2 text-[11px] text-[var(--color-text-muted)] italic">
                No matches
              </div>
            ) : (
              filtered.map((option, i) => {
                const isActive = option.id === value
                const isHighlighted = i === highlightIndex

                return (
                  <button
                    key={option.id ?? '__all__'}
                    onClick={() => handleSelect(option.id)}
                    onMouseEnter={() => setHighlightIndex(i)}
                    // Lit (pointer or arrows: one highlight) in the menu's shape.
                    {...MENU_ROW}
                    className={`w-full flex items-center gap-2 px-3 py-1.5 text-left text-[11px] transition-colors cursor-pointer ${
                      isHighlighted
                        ? 'bg-[var(--color-accent)]/15 text-[var(--color-text-primary)]'
                        : isActive
                          ? 'text-[var(--color-accent)]'
                          : 'text-[var(--color-text-secondary)] hover:bg-white/[0.04]'
                    }`}
                  >
                    {option.color ? (
                      <span className="w-2 h-2 flex-shrink-0" style={{ backgroundColor: option.color }} />
                    ) : (
                      <span className="w-2 flex-shrink-0" />
                    )}
                    <PickerOptionLabel name={option.name} count={option.count} />
                    {isActive && (
                      <svg className="w-3 h-3 flex-shrink-0 text-[var(--color-accent)]" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2.5}>
                        <path strokeLinecap="round" strokeLinejoin="round" d="M5 13l4 4L19 7" />
                      </svg>
                    )}
                  </button>
                )
              })
            )}
          </div>
        </div>
      )}
    </div>
  )
}

/** A group: two stacked squares, the front one in the group's colour. */
function GroupGlyph({ color }: { color?: string | null }): React.JSX.Element {
  return (
    <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true" data-focus-group-glyph="" className="flex-shrink-0">
      <rect x="3.5" y="0.5" width="8" height="8" fill="none" stroke="currentColor" strokeWidth="1" />
      <rect x="0" y="3" width="9" height="9" fill={color ?? 'currentColor'} />
    </svg>
  )
}
