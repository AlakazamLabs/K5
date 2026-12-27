// Saving in the usual viewer (⌘S, a host's Save button): never over another
// save without a word.
//
//   - Every write names the text the edit began from (`expect`,
//     lib/editor/save-model/write.ts); the server writes nothing if the file
//     is another by then. A server from before the check ignores it and
//     writes, as it always did.
//   - Refused, failed or gone: nothing is written, the text stays unsaved in
//     the editor, and a bar says so. Their version can be looked at beside
//     yours; only from there can yours replace it, and that write names their
//     version, so a third save is never lost either.
//   - Saves go one after the other, each from what the last one wrote. Text
//     typed while one is on its way stays, unsaved.
//   - A save belongs to the file it was asked for. The pane can show another
//     one meanwhile: a late answer then moves nothing there.

import { Suspense, lazy, useCallback, useEffect, useRef, useState, type ReactNode, type RefObject } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { isHostSwitchedError } from '@/lib/daemon-cli'
import { copyPath, saveNoticeView, type SaveNotice, type SaveNoticeView } from '@/lib/editor/save-model/notices'
import { failureReason, writeChecked } from '@/lib/editor/save-model/write'
import { readFileText } from '@/lib/read-file-text'
import { SAVE_CSS } from '@/components/Editor/saveCss'
import { SaveNoticeBar } from '@/components/Editor/SaveNoticeBar'
import { LIVE_SHELL_CSS } from '@/components/LiveView/shell/shellCss'
import { useTabWidth } from '@/components/LiveView/shell/useLiveShell'
import { PRODUCT_NAME } from '@/lib/brand'

const CompareView = lazy(() => import('@/components/Editor/CompareView').then((m) => ({ default: m.CompareView })))

/** The text on the server an edit began from; null: no file was there. */
type Base = string | null

/** What saving knows of one file. */
interface File {
  path: string
  /** A new document whose name was taken: the name the tab still has. */
  was: string | null
  scope: ServerScope
  /** The server it is on: a window's scope moves on when it switches. */
  connection: string
  /** The text an edit now would begin from. */
  base: Base
  /** A save of ours landed. */
  written: boolean
  failures: number
  queue: Promise<void>
}

type Action = 'look' | 'back' | 'replace' | SaveNoticeView['actions'][number]['id']
type Notice = SaveNotice | { kind: 'changed'; theirs: string; looking: boolean }

function noticeView(n: Notice, fileName: string): SaveNoticeView<Action> {
  // Your text was never in the file: this viewer saves only when asked.
  if (n.kind === 'used-theirs') return { ...saveNoticeView(n, fileName), line: 'Your text isn’t shown any more. Undo brings it back.' }
  if (n.kind !== 'changed') return saveNoticeView(n, fileName)
  return {
    tone: 'warn',
    role: 'alert',
    icon: 'warn',
    title: `${fileName} was changed while you had unsaved text.`,
    line: n.looking ? 'Nothing is written until you choose. Using theirs drops your text; replacing drops theirs.' : 'Nothing was written. Your text is still here.',
    // What drops a text comes only after looking, and last.
    actions: n.looking
      ? [
          { id: 'save-copy', label: 'Save a copy', primary: true },
          { id: 'back', label: 'Back to my text' },
          { id: 'use-theirs', label: 'Use their version', hint: `Takes the file as it was saved outside ${PRODUCT_NAME}. Undo brings your text back` },
          { id: 'replace', label: 'Replace their save', hint: 'Writes your text over their version' },
        ]
      : [
          { id: 'look', label: 'Look at their version', primary: true },
          { id: 'save-copy', label: 'Save a copy' },
        ],
    closable: false,
  }
}

/** Narrower than this the buttons go below the words, as in the editors. */
const NARROW_BELOW = 900

/** The editors' own save bar, over the usual viewer. */
function ViewerSaveBar({ view, kind, onAction }: { view: SaveNoticeView<Action>; kind: string; onAction: (id: Action | 'dismiss') => void }): ReactNode {
  const [outer, width] = useTabWidth(undefined)
  return (
    <div ref={outer} data-testid="file-viewer-save-notice" className="ed-tab flex-shrink-0">
      <style>{LIVE_SHELL_CSS + SAVE_CSS}</style>
      <div className="lv-shell" data-narrow={width < NARROW_BELOW ? '' : undefined}>
        <SaveNoticeBar<Action> view={view} kind={kind} onAction={onAction} />
      </div>
    </div>
  )
}

export interface CheckedSaveOptions {
  scope: ServerScope
  filePath: string
  /** The file's text as last read or written. */
  content: string
  /** The buffer; null: not edited. */
  editedContent: string | null
  /** No file was there when it was read. */
  absent: boolean
  setContent: (text: string) => void
  setEditedContent: (next: string | null | ((was: string | null) => string | null)) => void
  /** Not text: nothing may write it. */
  locked: () => boolean
  /** The file is known to be gone: a save makes it again, if it still is. */
  knownDeleted: () => boolean
  /** A new document, not made yet. */
  isNew: (path: string) => boolean
  /** Its first save: it picks a free name, and answers the path it got. */
  firstSave: (path: string, text: string) => Promise<string>
  /** Open a file in its own tab. */
  openFile: (path: string) => void
  /** A write landed there. */
  onWritten: (path: string) => void
}

export interface CheckedSave {
  saving: boolean
  /** Resolves to what made it fail, for a view with a bar of its own; null:
   *  it didn't fail (a conflict is told in `bar`). Never throws. */
  save: (text?: string) => Promise<unknown>
  /** The bar over the editor. */
  bar: ReactNode
  /** Their version beside yours, in the editor's place, or null. */
  compare: ReactNode
  /** Saves still on their way are done; then the text the server has. */
  settled: () => Promise<Base>
}

/** The window is on another server now: nothing of this file goes there. */
const moved = (f: File): boolean => f.scope.connectionKey !== f.connection

export function useCheckedSave(o: CheckedSaveOptions): CheckedSave {
  const live = useRef(o)
  live.current = o
  const [saving, setSaving] = useState(false)
  const [notice, setNotice] = useState<Notice | null>(null)
  const file = useRef<File | null>(null)
  const connection = o.scope.connectionKey
  if (!file.current || connection !== file.current.connection || (o.filePath !== file.current.path && o.filePath !== file.current.was))
    file.current = { path: o.filePath, was: null, scope: o.scope, connection, base: null, written: false, failures: 0, queue: Promise.resolve() }
  if (o.filePath === file.current.path) file.current.was = null
  // With nothing unsaved, an edit begins from what the editor shows now.
  const dirty = o.editedContent !== null && o.editedContent !== o.content
  if (!dirty) file.current.base = o.absent ? null : o.content
  /** Use their version's Undo. */
  const replaced = useRef<string | null>(null)
  /** Where the last copy is. */
  const copy = useRef<string | null>(null)

  useEffect(() => {
    setNotice(null)
    setSaving(false)
  }, [o.filePath, connection])

  /** `over`: write over this version (Save it again, Replace their save). */
  const save = useCallback((given?: string, over?: Base): Promise<unknown> => {
    const f = file.current as File
    const shown = (): boolean => file.current === f
    const asked = live.current
    const text = given ?? asked.editedContent
    if (asked.locked() || text === null || text === undefined) return Promise.resolve(null)
    const isNew = asked.isNew(f.path)
    const gone = asked.knownDeleted()
    let failure: unknown = null
    const write = async (): Promise<void> => {
      if (moved(f) || (shown() && live.current.locked())) return
      if (over === undefined && text === (f.base ?? '')) return
      if (shown()) setSaving(true)
      try {
        if (isNew && !f.written) {
          const at = await asked.firstSave(f.path, text)
          if (at !== f.path) [f.was, f.path] = [f.path, at]
        } else {
          const r = await writeChecked(f.scope, f.path, text, over !== undefined ? over : gone && !f.written ? null : f.base)
          if (!r.ok) {
            const theirs = r.current?.content
            if (shown()) setNotice(r.code === 'file_missing' ? { kind: 'missing' } : theirs === undefined ? { kind: 'unmergeable' } : { kind: 'changed', theirs, looking: false })
            return
          }
        }
        f.base = text
        f.written = true
        f.failures = 0
        if (!shown()) return
        live.current.onWritten(f.path)
        live.current.setContent(text)
        live.current.setEditedContent((was) => (was === text ? null : was))
        setNotice(null)
      } catch (err) {
        if (isHostSwitchedError(err)) return
        failure = err
        console.error('[file-viewer] Save failed:', err)
        f.failures++
        if (shown()) setNotice({ kind: 'failed', reason: failureReason(err), second: f.failures > 1 })
      } finally {
        if (shown()) setSaving(false)
      }
    }
    f.queue = f.queue.then(write)
    return f.queue.then(() => failure)
  }, [])
  const settled = useCallback((): Promise<Base> => {
    const f = file.current as File
    return f.queue.then(() => f.base)
  }, [])

  const saveCopy = async (): Promise<void> => {
    const f = file.current as File
    const say = (n: Notice): void => void (file.current === f && setNotice(n))
    const text = o.editedContent ?? o.content
    try {
      for (let n = 1; n <= 20; n++) {
        if (moved(f)) return
        const path = copyPath(f.path, n)
        const r = await writeChecked(f.scope, path, text, null)
        if (r.ok) {
          if (file.current === f) copy.current = path
          return say({ kind: 'copied', name: path.slice(path.lastIndexOf('/') + 1) })
        }
        if (r.code !== 'file_exists') break
      }
      say({ kind: 'copy-failed', reason: 'every copy name is taken' })
    } catch (err) {
      if (!isHostSwitchedError(err)) say({ kind: 'copy-failed', reason: failureReason(err) })
    }
  }

  const take = (theirs: string): void => {
    ;(file.current as File).base = theirs
    live.current.onWritten(o.filePath)
    o.setContent(theirs)
    o.setEditedContent(null)
  }

  const onAction = (id: Action | 'dismiss'): void => {
    const f = file.current as File
    switch (id) {
      case 'look':
      case 'back':
        return setNotice((n) => (n?.kind === 'changed' ? { ...n, looking: id === 'look' } : n))
      case 'retry':
        return void save()
      case 'save-again':
        return void save(undefined, null)
      case 'replace':
        return notice?.kind === 'changed' ? void save(undefined, notice.theirs) : undefined
      case 'save-copy':
        return void saveCopy()
      case 'open-copy':
        return copy.current === null ? undefined : o.openFile(copy.current)
      case 'use-theirs':
        if (notice?.kind !== 'changed') return
        replaced.current = o.editedContent
        take(notice.theirs)
        return setNotice({ kind: 'used-theirs' })
      case 'undo-use-theirs':
        o.setEditedContent(replaced.current)
        return setNotice(null)
      case 'reload':
        if (moved(f)) return
        return void readFileText(f.scope, f.path).then(
          (theirs) => {
            if (file.current !== f) return
            take(theirs)
            setNotice(null)
          },
          () => {
            /* The bar stays: Save a copy still keeps the words. */
          },
        )
      case 'dismiss':
        return setNotice(null)
    }
  }

  // The words are gone (discarded, or typed back): nothing left to ask.
  const shown = notice && (dirty || notice.kind === 'used-theirs' || notice.kind === 'copied') ? notice : null
  const view = shown && noticeView(shown, o.filePath.slice(o.filePath.lastIndexOf('/') + 1))
  return {
    saving,
    save: useCallback((text?: string) => save(text), [save]),
    settled,
    bar: view && shown && <ViewerSaveBar view={view} kind={shown.kind} onAction={onAction} />,
    compare:
      shown?.kind === 'changed' && shown.looking ? (
        <div className="ed-tab flex min-h-0 flex-1 flex-col">
          <style>{SAVE_CSS}</style>
          <Suspense fallback={null}>
            <CompareView before={o.editedContent ?? ''} now={shown.theirs} heads={COMPARE_HEADS} />
          </Suspense>
        </div>
      ) : null,
  }
}

const COMPARE_HEADS = { before: ['Your text', ', not saved'], now: ['Their version', ', as saved in the file'] } as const
