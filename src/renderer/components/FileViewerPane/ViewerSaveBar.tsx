// The editors' own save bar, over the usual viewer.

import type { ReactNode } from 'react'
import { SAVE_CSS } from '@/components/Editor/saveCss'
import { SaveNoticeBar } from '@/components/Editor/SaveNoticeBar'
import { LIVE_SHELL_CSS } from '@/components/LiveView/shell/shellCss'
import { useTabWidth } from '@/components/LiveView/shell/useLiveShell'
import type { SaveNoticeView } from '@/lib/editor/save-model/notices'

/** Narrower than this the buttons go below the words, as in the editors. */
const NARROW_BELOW = 900

export function ViewerSaveBar<A extends string>({ view, kind, onAction }: { view: SaveNoticeView<A>; kind: string; onAction: (id: NoInfer<A> | 'dismiss') => void }): ReactNode {
  const [outer, width] = useTabWidth(undefined)
  return (
    <div ref={outer} data-testid="file-viewer-save-notice" className="ed-tab flex-shrink-0">
      <style>{LIVE_SHELL_CSS + SAVE_CSS}</style>
      <div className="lv-shell" data-narrow={width < NARROW_BELOW ? '' : undefined}>
        <SaveNoticeBar<A> view={view} kind={kind} onAction={onAction} />
      </div>
    </div>
  )
}
