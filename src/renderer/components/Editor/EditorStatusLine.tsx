// The editor's status line (build-editors.md E1b; the notes' §8): quiet,
// under the text. Markdown: N words · N min read · the save word (Source
// adds Ln, Col). Code: Ln, Col · the save word, then language, encoding and
// line endings. The view's toggles (Full width, Wrap) sit on the right; in a
// narrow tab they, and code's file facts, fold behind one Display button
// that opens a small group above it. When the line is still too long, the
// words and the reading time go first, then the save word is shortened; the
// buttons always stay inside.

import { useEffect, useRef, useState } from 'react'
import { OfflineGlyph } from '@/components/LiveView/shell/glyphs'
import { useTip } from '@/lib/tip'

export interface StatusToggle {
  id: string
  label: string
  on: boolean
  onToggle: () => void
}

export interface StatusItem {
  id: string
  node: React.ReactNode
}

function Check(): React.JSX.Element {
  return (
    <svg aria-hidden="true" width="11" height="11" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="M3 8.5 6.5 12 13 4.5" />
    </svg>
  )
}

/** The save word: a tick when saved, a dot while it waits, a cross when it failed. */
export function SaveWord({ word, tone = word === 'Saved' ? 'ok' : 'pending' }: { word: string; tone?: 'ok' | 'pending' | 'bad' | 'offline' }): React.JSX.Element {
  const tip = useTip()
  return (
    <>
      {tone === 'offline' ? (
        <span aria-hidden="true" className="ed-offline inline-flex">
          <OfflineGlyph size={11} />
        </span>
      ) : tone === 'ok' ? (
        <span className="ed-ok inline-flex">
          <Check />
        </span>
      ) : tone === 'bad' ? (
        <span aria-hidden="true" className="ed-bad inline-flex">
          <svg width="11" height="11" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round">
            <circle cx="8" cy="8" r="6.5" />
            <path d="M5.8 5.8l4.4 4.4M10.2 5.8l-4.4 4.4" />
          </svg>
        </span>
      ) : (
        <span aria-hidden="true" className="ed-unsaved-dot" />
      )}
      <span data-tone={tone} title={tip(word)} className="ed-word">
        {word}
      </span>
    </>
  )
}

function Toggles({ toggles }: { toggles: StatusToggle[] }): React.JSX.Element {
  const tip = useTip()
  return (
    <>
      {toggles.map((t) => (
        <button key={t.id} type="button" data-k2-chamfer="chip" aria-pressed={t.on} title={tip(t.label)} onClick={t.onToggle} className="ed-tog no-drag">
          {t.on ? <Check /> : null}
          {t.label}
        </button>
      ))}
    </>
  )
}

function Facts({ facts }: { facts: StatusItem[] }): React.JSX.Element | null {
  if (facts.length === 0) return null
  return (
    <span className="ed-facts">
      {facts.map((f) => (
        <span key={f.id} data-testid={`ed-stat-${f.id}`} className="ed-si">
          {f.node}
        </span>
      ))}
    </span>
  )
}

/** What the line can do without when it's too long. */
const GIVES: readonly string[] = ['words', 'read']

function Item({ item, dot }: { item: StatusItem; dot: boolean }): React.JSX.Element {
  return (
    <>
      <span data-testid={`ed-stat-${item.id}`} data-item={item.id} className="ed-si">
        {item.node}
      </span>
      {dot ? (
        <span aria-hidden="true" className="ed-sdot">
          ·
        </span>
      ) : null}
    </>
  )
}

export function EditorStatusLine({ items, toggles, facts, narrow }: { items: StatusItem[]; toggles: StatusToggle[]; facts: StatusItem[]; narrow: boolean }): React.JSX.Element {
  const [open, setOpen] = useState(false)
  const group = useRef<HTMLDivElement>(null)
  const button = useRef<HTMLButtonElement>(null)
  useEffect(() => {
    if (!narrow) setOpen(false)
  }, [narrow])
  useEffect(() => {
    if (!open) return
    group.current?.querySelector<HTMLElement>('button')?.focus()
    const away = (e: MouseEvent): void => {
      const t = e.target as Node
      if (!group.current?.contains(t) && !button.current?.contains(t)) setOpen(false)
    }
    document.addEventListener('mousedown', away)
    return () => document.removeEventListener('mousedown', away)
  }, [open])

  const folds = narrow && (toggles.length > 0 || facts.length > 0)
  const gives = items.filter((it) => GIVES.includes(it.id))
  const stays = items.filter((it) => !GIVES.includes(it.id))
  return (
    <div data-testid="editor-status" className="ed-status">
      {/* Laid from the end, so what doesn't fit wraps out of sight from the start (editorCss). */}
      <div className="ed-items">
        {gives.map((it, i) => (
          <span key={it.id} style={{ order: gives.length - i }}>
            <Item item={it} dot={i < gives.length - 1 || stays.length > 0} />
          </span>
        ))}
        <span className="ed-stays">
          {stays.map((it, i) => (
            <Item key={it.id} item={it} dot={i < stays.length - 1} />
          ))}
        </span>
      </div>
      {folds ? (
        <>
          <button ref={button} type="button" data-k2-chamfer="chip" aria-haspopup="true" aria-expanded={open} onClick={() => setOpen((o) => !o)} className="ed-tog no-drag">
            <svg aria-hidden="true" width="11" height="11" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round">
              <path d="M3 4h10M3 8h10M3 12h10" />
            </svg>
            Display
          </button>
          {open ? (
            <div
              ref={group}
              role="group"
              aria-label="Display"
              data-k2-chamfer="control"
              className="ed-display"
              onKeyDown={(e) => {
                if (e.key !== 'Escape') return
                e.stopPropagation()
                setOpen(false)
                button.current?.focus()
              }}
            >
              <Toggles toggles={toggles} />
              <Facts facts={facts} />
            </div>
          ) : null}
        </>
      ) : (
        <>
          {toggles.length ? (
            <span className="ed-togs">
              <Toggles toggles={toggles} />
            </span>
          ) : null}
          <Facts facts={facts} />
        </>
      )}
    </div>
  )
}
