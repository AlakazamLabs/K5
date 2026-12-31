// The file that opens has unsaved text on this computer whose writer was never
// known (lib/editor/save-model/drafts.ts, `nobodysTexts`): a line says that it is
// there. No text, no way to it, and no way to drop it: OK puts the line away for
// this login. The writer's own session gets the text itself, and no line.

import { useEffect, useState, type ReactNode } from 'react'
import { hideNobodys, nobodysTexts, type DraftHome, type NobodysText } from '@/lib/editor/save-model/drafts'
import { within } from '@/lib/editor/save-model/within'
import { isWebClient } from '@/lib/is-web'
import { onLoginKnown } from '@/lib/login-id'

/** Who put the line away is known by the login. No answer by then: it is shown. */
const ASK_MS = 3_000
const NONE: readonly NobodysText[] = []

/** `holds`: the file's text; null: not read yet. */
export function useNobodysLine(home: DraftHome, path: string, holds: string | null): ReactNode {
  const [found, setFound] = useState<{ home: DraftHome; path: string; texts: readonly NobodysText[] }>({ home, path, texts: NONE })
  useEffect(() => {
    if (holds === null) return
    let on = true
    const look = async (): Promise<void> => {
      await within(home.ask(), ASK_MS)
      const texts = await nobodysTexts(home, path, holds)
      if (on) setFound({ home, path, texts })
    }
    void look()
    const off = onLoginKnown(() => void look())
    return () => {
      on = false
      off()
    }
  }, [home, path, holds])
  const texts = found.home === home && found.path === path ? found.texts : NONE
  if (texts.length === 0) return null
  return (
    <div role="status" data-testid="file-viewer-nobodys-text" className="flex flex-shrink-0 items-center gap-2 border-b border-[var(--color-border)] bg-[var(--color-bg-stripe)] px-3 py-1 text-[11px] text-[var(--color-text-secondary)]">
      <span className="min-w-0 flex-1">
        This {isWebClient() ? 'browser' : 'computer'} has unsaved text for this file. It isn’t known who wrote it, so it isn’t shown.
      </span>
      <button
        type="button"
        className="shrink-0 rounded-[var(--radius-field)] border border-[var(--color-border)] px-2 py-0.5 text-[var(--color-text-primary)] hover:bg-[var(--color-bg-hover)]"
        onClick={() => {
          setFound({ home, path, texts: NONE })
          void hideNobodys(home, texts)
        }}
      >
        OK
      </button>
    </div>
  )
}
