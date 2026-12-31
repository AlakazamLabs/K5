// "You have text here that was never saved.": the bar of a file whose own text
// this computer kept (its tab closed and it couldn't be written), in the usual
// viewer. The new editors bring it back themselves.
//
//   - Nothing goes into the text, or the file, before the person says so.
//   - Show it: the text, unsaved, merged with what the file has become since.
//     What is typed already is stored first and offered next; not stored, it
//     stays where it is and nothing is shown.
//   - What is shown stays kept until it is saved; discarded, it is offered again.
//   - Drop it: gone, with Undo for as long as the file is open.
//   - Only its writer's (`leftovers`). One whose writer isn't known: nobodys-line.

import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react'
import { bringBack, clearDraft, draftsSettled, dropLeftover, fileHolds, leftovers, onLeftovers, putAside, putDraft, takeOver, type Draft, type DraftHome, type Leftover } from '@/lib/editor/save-model/drafts'
import { saveNoticeView, type SaveNoticeView } from '@/lib/editor/save-model/notices'
import { restoreDraft } from '@/lib/editor/save-model/useSaveModel'
import { onLoginKnown } from '@/lib/login-id'
import { ViewerSaveBar } from './ViewerSaveBar'

type Action = 'show-leftover' | 'drop-leftover' | 'undo' | 'retry'
const BACK = { id: 'undo' as const, label: 'Undo', hint: 'Brings the dropped text back' }

export interface KeptTextHost {
  home: DraftHome
  path: string
  /** The file's text as read. */
  content: string
  /** No file was there when it was read. */
  absent: boolean
  /** What is typed and not saved; null: nothing. */
  held: string | null
  /** False: not read yet, not to be typed in, an editor that does this itself,
   *  or its writer isn't who is here. */
  on: boolean
  setText: (text: string) => void
  /** The kept text goes into the editor (`setText` follows): to be shown, from
   *  where it differs from the file. A preview may draw the file as saved. */
  onShow?: (at: number) => void
}

/** Where two texts part. */
function partsAt(a: string, b: string): number {
  let i = 0
  while (i < a.length && i < b.length && a[i] === b[i]) i++
  return i
}

export function useKeptText(o: KeptTextHost): ReactNode {
  const live = useRef(o)
  live.current = o
  const { home, path, content, held, on } = o
  const [found, setFound] = useState<readonly Leftover[]>([])
  const [dropped, setDropped] = useState<readonly Leftover[]>([])
  const [refused, setRefused] = useState(false)
  /** One is in the text, and what was in it last. */
  const shown = useRef<{ last: string; from: Draft | null } | null>(null)
  const busy = useRef(false)
  /** Counts the files shown: work for one never ends in the next. */
  const turn = useRef(0)

  const look = useCallback(async (): Promise<void> => {
    const mine = turn.current
    await draftsSettled()
    // While one is shown it is this open file's own, not left over.
    if (turn.current !== mine || shown.current || !live.current.on) return
    const all = await leftovers(home, path)
    if (turn.current === mine && !shown.current && live.current.on) setFound(all)
  }, [home, path])

  // Another file, or the same one for somebody else: what was found is gone
  // before anything is drawn, not after it.
  const [at, setAt] = useState({ home, path })
  if (at.home !== home || at.path !== path) {
    setAt({ home, path })
    setFound([])
    setDropped([])
    setRefused(false)
  }
  useEffect(() => {
    setFound([])
    setDropped([])
    setRefused(false)
    shown.current = null
    return () => void turn.current++
  }, [home, path])
  // Reading the file again puts this off and on: what is shown stays shown.
  useEffect(() => {
    if (!on) return
    void look()
    const offs = [onLoginKnown(() => void look()), onLeftovers(() => void look())]
    return () => {
      for (const off of offs) off()
    }
  }, [look, on])

  // The file has that text already: nothing to say.
  const offered = on ? found.filter((l) => l.draft.text !== content) : []
  useEffect(() => {
    if (on && found.some((l) => l.sure && l.draft.text === content)) void fileHolds(home, path, content).then(look)
  }, [on, home, path, content, found, look])

  // What was shown is saved (the file holds what was held last), or discarded.
  useEffect(() => {
    const s = shown.current
    if (!s) return
    if (held !== null) {
      s.last = held
      return
    }
    shown.current = null
    // Not all of it could move here when it was shown: what is left goes too.
    const gone = async (): Promise<unknown> => (await clearDraft(home, path), s.from && dropLeftover(s.from))
    void (content === s.last ? gone() : Promise.resolve()).then(look)
  }, [held, content, home, path, look])

  const show = async (l: Leftover): Promise<void> => {
    const here = turn.current
    setRefused(false)
    // What is typed while it is being stored is stored as well.
    const now = (): string | null => live.current.held
    for (let stored: string | null = null, text = now(); text !== null && text !== stored; text = now()) {
      const { content: base, absent } = live.current
      const safe = (await putDraft(home, path, text, absent ? null : base)) && (await putAside(home, path))
      if (turn.current !== here) return
      if (!safe) return setRefused(true)
      stored = text
    }
    const { content: disk, absent, setText } = live.current
    const r = restoreDraft(l.draft, disk, absent)
    // The file has all of it by now.
    const other = (x: Leftover): boolean => x.draft.key !== l.draft.key
    if (!r) {
      setFound((all) => all.filter(other))
      if (l.sure) await dropLeftover(l.draft)
      return look()
    }
    if (!live.current.on) return
    shown.current = { last: r.text, from: l.sure ? l.draft : null }
    setFound((all) => all.filter(other))
    live.current.onShow?.(partsAt(r.text, disk))
    setText(r.text)
    if (l.sure) await takeOver(home, l.draft)
    // The rest, and what was typed before: beside the one that is shown.
    const rest = (await leftovers(home, path, undefined, true)).filter(other)
    if (turn.current === here) setFound(rest)
  }

  const act = async (id: Action | 'dismiss'): Promise<void> => {
    const l = offered[0]
    const here = turn.current
    if (id === 'dismiss') return refused ? setRefused(false) : setDropped([])
    if ((id === 'show-leftover' || id === 'retry') && l) return show(l)
    if (id === 'drop-leftover' && l) {
      setDropped((all) => [...all, l])
      setFound((all) => all.filter((x) => x !== l))
      await dropLeftover(l.draft)
    }
    const last = dropped.at(-1)
    if (id === 'undo' && last) {
      setDropped((all) => all.filter((d) => d !== last))
      await bringBack(last.draft)
      if (turn.current !== here) return
      setFound((all) => [last, ...all])
    }
  }
  const onAction = (id: Action | 'dismiss'): void => {
    // One press at a time.
    if (busy.current) return
    busy.current = true
    void act(id)
      .catch((err) => console.error('[kept-text]', err))
      .finally(() => (busy.current = false))
  }

  if (!on) return null
  const view = refused ? refusedView() : viewOf(offered[0], dropped.length > 0)
  return view && <ViewerSaveBar<Action> view={view} kind={refused ? 'leftover-refused' : offered[0] ? 'leftover' : 'leftover-dropped'} onAction={onAction} />
}

/** What is typed couldn't be stored, so nothing takes its place. */
const refusedView = (): SaveNoticeView<Action> => ({
  ...saveNoticeView({ kind: 'copy-failed', reason: '' }, ''),
  title: 'Couldn’t open your earlier text: what you’ve typed now couldn’t be kept first.',
  line: 'Nothing is lost. Copy what you need, then try again.',
  actions: [{ id: 'retry', label: 'Retry', primary: true }],
  closable: true,
})

function viewOf(l: Leftover | undefined, undo: boolean): SaveNoticeView<Action> | null {
  const look = { tone: 'info', role: 'status', icon: 'history' } as const
  if (!l) return undo ? { ...look, title: 'Dropped.', line: null, actions: [BACK], closable: true } : null
  return {
    ...look,
    title: 'You have text here that was never saved.',
    line: l.sure ? null : 'It may still be open in another window.',
    actions: [{ id: 'show-leftover', label: 'Show it', primary: true }, { id: 'drop-leftover', label: 'Drop it' }, ...(undo ? [BACK] : [])],
    closable: false,
  }
}
