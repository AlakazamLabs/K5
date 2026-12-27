// Compare after a merge (notes v3.1, v3.2): "Before external edit" (your
// text as it was) against now, in the editor's place, read only. Rows are
// aligned by a line diff (@codemirror/merge), so only the lines that differ
// are marked, in the colour of that side's name. Unchanged runs fold, two lines
// of context kept. A narrow tab shows one column (unified).

import { useEffect, useRef } from 'react'
import { EditorState, type Extension } from '@codemirror/state'
import { EditorView } from '@codemirror/view'
import { MergeView, unifiedMergeView } from '@codemirror/merge'
import { useTabWidth } from '@/components/LiveView/shell/useLiveShell'
import { buildFontFamilyExtension, getHighlightExtension, getThemeExtension, FOLLOW_APP_THEME_ID } from '@/lib/editor/theme'
import { useSettingsStore } from '@/stores/settings'

const base = (): Extension[] => [
  EditorState.readOnly.of(true),
  // The folds read as a link (notes v3.2): "Show 22 unchanged lines".
  EditorState.phrases.of({ '$ unchanged lines': 'Show $ unchanged lines' }),
  EditorView.editable.of(false),
  EditorView.lineWrapping,
  getThemeExtension(FOLLOW_APP_THEME_ID),
  getHighlightExtension(FOLLOW_APP_THEME_ID),
  // The code editor's own font.
  buildFontFamilyExtension(useSettingsStore.getState().editor?.fontFamily || 'MesloLGM Nerd Font', false),
]

const COLLAPSE = { margin: 2, minSize: 4 }

/** Narrower than this, one column. */
const ONE_COLUMN_BELOW = 900

/** Each side's name, and what follows it. */
type Heads = { before: readonly [string, string]; now: readonly [string, string] }
const MERGE_HEADS: Heads = { before: ['Before external edit', ', your text as it was'], now: ['Now', ', with the save merged in'] }

export function CompareView({ before, now, width, heads = MERGE_HEADS }: { before: string; now: string; width?: number; heads?: Heads }): React.JSX.Element {
  const host = useRef<HTMLDivElement>(null)
  const [outer, w] = useTabWidth(width)
  const narrow = w < ONE_COLUMN_BELOW
  useEffect(() => {
    const parent = host.current
    if (!parent) return
    if (narrow) {
      const view = new EditorView({ parent, doc: now, extensions: [...base(), unifiedMergeView({ original: before, mergeControls: false, collapseUnchanged: COLLAPSE })] })
      return () => view.destroy()
    }
    const view = new MergeView({ parent, a: { doc: before, extensions: base() }, b: { doc: now, extensions: base() }, collapseUnchanged: COLLAPSE, gutter: true })
    return () => view.destroy()
  }, [before, now, narrow])

  return (
    <div ref={outer} data-testid="ed-compare" data-narrow={narrow ? '' : undefined} className="ed-compare flex min-h-0 flex-1 flex-col">
      <div className="ed-compare-heads">
        <span className="ed-compare-head" data-side="before">
          <b>{heads.before[0]}</b>{heads.before[1]}
        </span>
        <span className="ed-compare-head" data-side="now">
          <b>{heads.now[0]}</b>{heads.now[1]}
        </span>
      </div>
      <div ref={host} className="ed-compare-body min-h-0 flex-1 overflow-auto" aria-label={`${heads.before[0]}, compared with ${heads.now[0].toLowerCase()}`} role="region" />
    </div>
  )
}
