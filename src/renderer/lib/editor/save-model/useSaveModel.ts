// Saving a plain file in the editor frame (build-editors.md E1c): the
// reducer's phases driven by real writes.
//   - Autosave 800 ms after typing stops, on blur, and (FileViewerPane's
//     leave flush, `leaveWrite`) when the tab closes. ⌘S saves now.
//   - Every write sends `expect`. A 409 with the file's text merges three
//     ways (merge3) and says so after the fact; one without it (an App
//     guest) or a missing file stops autosave and asks.
//   - "Undo their save" puts your text back and holds it: the file keeps their
//     save, and only "Replace their save" writes over it. Until then the base
//     is the text from before their save, so any other write (the tab
//     closing) is refused by the disk check and stays a draft.
//   - The buffer is kept on this computer as a draft until a save lands, and
//     comes back after a restart with the restore bar.
// Read-only and locked files never write.

import { useCallback, useEffect, useMemo, useReducer, useRef, useState } from 'react'
import { daemonCliGet, isHostSwitchedError } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'
import { useAuthorScope } from '@/lib/author'
import { clearDraft, DRAFT_VERSION, draftHome, dropLeftover, getDraft, putDraft, takeOver, type Draft, type DraftHome } from './drafts'
import { merge3, type KeptPair } from './merge3'
import { saveNoticeView, type SaveActionId, type SaveNotice, type SaveNoticeView } from './notices'
import { canAutosave, copyStatus, INITIAL_SAVE, saveReducer, saveStatus, type SaveState, type SaveStatus } from './reducer'
import { EVERY_NAME_TAKEN, nameOf, saveCopyBeside } from './save-copy'
import { failureReason, writeChecked } from './write'

/** Typing stops this long before autosave writes. */
export const AUTOSAVE_IDLE_MS = 800
/** The draft is written this long after the last change. */
export const DRAFT_IDLE_MS = 250

export interface SaveModelOptions {
  scope: ServerScope
  /** Whose the text is and where it is kept, when the view around knows: then
   *  `scope` is that person's already (`Author.scope`). */
  home?: DraftHome
  filePath: string
  /** The file's text as K2 last read it. */
  base: string
  /** K2 saw no file there (a new file): writes expect "absent". */
  baseAbsent: boolean
  /** The buffer. */
  text: string
  /** Read only, or not text: never write. */
  locked: boolean
  /** An Untitled document's first save picks a free name (FileViewerPane's). */
  saveNew?: (text: string) => Promise<void>
  /** Set the buffer; null = the file's text. */
  setText: (text: string | null) => void
  /** The file's text changed (a save landed, or a merge read it). */
  setBase: (text: string) => void
  /** Open a file in its own tab. */
  openFile?: (path: string) => void
}

export interface MergeRecord {
  /** The file as K2 had read it before that save; null: there was none. */
  was: string | null
  /** Your buffer before the merge ("Before external edit"). */
  before: string
  /** The file as saved outside K2. */
  theirs: string
  /** The merged text. */
  merged: string
  kept: KeptPair[]
}

/** After Undo their save, until the person chooses. */
interface Held {
  /** The file's text now, as far as K2 knows: what a replace expects. */
  disk: string
  /** The buffer the undo took away (Bring their save back). */
  now: string
}

/** What a restart brings back: the draft as is, or merged with a file that
 *  changed while K2 was closed. Null when there's nothing to restore. */
export function restoreDraft(draft: Pick<Draft, 'text' | 'base'>, disk: string, diskAbsent: boolean): { text: string; kept: KeptPair[] } | null {
  if (draft.text === disk && !(diskAbsent && draft.base === null)) return null
  // The file is gone: there is nothing to merge with, and the text is whole.
  if (diskAbsent || draft.base === disk) return { text: draft.text, kept: [] }
  const m = merge3(draft.base ?? '', disk, draft.text)
  return m.text === disk ? null : m
}

export interface SaveModel {
  state: SaveState
  status: SaveStatus | null
  notice: SaveNoticeView | null
  /** The raw notice (tests, shots). */
  noticeKind: SaveNotice['kind'] | null
  onAction: (id: SaveActionId) => void
  /** ⌘S. */
  saveNow: () => void
  /** The editor lost focus. */
  onBlur: () => void
  /** The last merge, while its notice is up (Compare, the kept marks). */
  merge: MergeRecord | null
  comparing: boolean
}

export function useSaveModel(o: SaveModelOptions): SaveModel {
  const [state, dispatch] = useReducer(saveReducer, INITIAL_SAVE)
  const [notice, setNotice] = useState<SaveNotice | null>(null)
  const [merge, setMerge] = useState<MergeRecord | null>(null)
  const [comparing, setComparing] = useState(false)
  const live = useRef(o)
  live.current = o
  const stateRef = useRef(state)
  stateRef.current = state
  const absentRef = useRef(o.baseAbsent)
  const inFlight = useRef(false)
  const mounted = useRef(true)
  /** The disk's text when a draft was restored (Undo goes back to it). */
  const restoredFrom = useRef<string | null>(null)
  /** Use their version's Undo: the buffer it replaced. */
  const replaced = useRef<string | null>(null)
  /** The last copy, and the text it holds. */
  const [copy, setCopy] = useState<{ path: string; text: string } | null>(null)
  const heldRef = useRef<Held | null>(null)
  /** Brought back to be looked at (`Draft.still`): as it is, nothing saves it but the person. */
  const still = useRef<string | null>(null)
  const { scope: at } = o
  // Whose the text is: who is signed in as the file opens, on the server it is
  // opened on, wherever the window goes.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const made = useMemo(() => draftHome(at), [at, o.filePath])
  const home = o.home ?? made
  /** For everything it writes: only while the text's author is signed in. */
  const guarded = useAuthorScope(at, o.filePath)
  const own = o.home ? at : guarded

  useEffect(() => {
    absentRef.current = o.baseAbsent
  }, [o.baseAbsent])

  /** `chosen`: the person pressed the button that replaces their save. */
  const save = useCallback(async (chosen = false): Promise<void> => {
    const { filePath, locked, saveNew, setBase, setText } = live.current
    const held = heldRef.current
    if (locked || inFlight.current || (held && !chosen)) return
    const text = live.current.text
    const base = live.current.base
    if (!stateRef.current.dirty && text === base && !absentRef.current) return
    inFlight.current = true
    setCopy(null)
    dispatch({ type: 'save' })
    try {
      if (saveNew) {
        await saveNew(text)
        if (!mounted.current) return
        dispatch({ type: 'saved', dirty: live.current.text !== text })
        setNotice((n) => (n?.kind === 'failed' ? null : n))
        return
      }
      const r = await writeChecked(own, filePath, text, held ? held.disk : absentRef.current ? null : base)
      // Undo their save was pressed while this write was out: the file moved
      // on, the held text doesn't.
      const since = heldRef.current !== held ? heldRef.current : null
      if (since && (r.ok || r.current?.content !== undefined)) {
        const now = r.ok ? text : (r.current?.content ?? '')
        heldRef.current = { disk: now, now: r.ok ? since.now : merge3(base, now, since.now).text }
        if (!r.ok) setMerge((m) => (m ? { ...m, theirs: now } : m))
        return
      }
      heldRef.current = null
      if (!mounted.current) {
        // What was typed on while it was under way is kept by the closing tab.
        if (r.ok && live.current.text === text) void clearDraft(home, filePath)
        return
      }
      if (r.ok) {
        absentRef.current = false
        setBase(text)
        const still = live.current.text !== text
        if (!still) {
          setText(null)
          void clearDraft(home, filePath)
        }
        dispatch({ type: 'saved', dirty: still })
        setNotice((n) => (n && (n.kind === 'failed' || n.kind === 'missing' || n.kind === 'copy-failed' || (held && (n.kind === 'undone' || n.kind === 'copied'))) ? null : n))
        return
      }
      if (r.code === 'file_missing') {
        dispatch({ type: 'conflict', code: 'file_missing' })
        setNotice({ kind: 'missing' })
        return
      }
      const theirs = r.current?.content
      if (theirs === undefined) {
        dispatch({ type: 'conflict', code: r.code })
        setNotice({ kind: 'unmergeable' })
        return
      }
      // Merge: base = what K2 read, theirs = the file now, yours = the buffer
      // (typing during the write included).
      const yours = live.current.text
      const was = absentRef.current ? null : base
      const m = merge3(was ?? '', theirs, yours)
      absentRef.current = false
      setBase(theirs)
      setText(m.text === theirs ? null : m.text)
      setMerge({ was, before: yours, theirs, merged: m.text, kept: m.kept })
      setComparing(false)
      setNotice({ kind: 'merged', kept: m.kept.length, comparing: false })
      dispatch(m.text === theirs ? { type: 'reset' } : { type: 'merged' })
    } catch (err) {
      if (!mounted.current) return
      // Nothing is asked: the window shows another server. It isn't saved, though,
      // and goes on with the next letter once the window is back.
      if (isHostSwitchedError(err)) return dispatch({ type: 'failed', reason: 'the window switched servers' })
      if (heldRef.current && heldRef.current !== held) return // held since: nothing of it was meant to be saved
      const reason = failureReason(err)
      const second = stateRef.current.failures >= 1
      dispatch({ type: 'failed', reason })
      setNotice({ kind: 'failed', reason, second })
    } finally {
      inFlight.current = false
    }
  }, [home, own])

  // The buffer changed: the reducer hears it, the draft is kept, autosave waits.
  const dirtyNow = o.text !== o.base || (o.baseAbsent && o.text !== '')
  useEffect(() => {
    if (still.current !== null && o.text === still.current) return
    still.current = null
    dispatch({ type: 'edit', dirty: dirtyNow })
    // Nothing of yours is left to hold (typed back, or the file was read again).
    if (dirtyNow || !heldRef.current) return
    heldRef.current = null
    setNotice(null)
    setMerge(null)
  }, [o.text, o.base, dirtyNow])

  const isNew = o.saveNew !== undefined
  useEffect(() => {
    if (o.locked || isNew) return
    const t = window.setTimeout(() => {
      if (dirtyNow) void putDraft(home, o.filePath, o.text, o.baseAbsent ? null : o.base)
      else void clearDraft(home, o.filePath)
    }, DRAFT_IDLE_MS)
    return () => window.clearTimeout(t)
  }, [o.text, o.base, o.baseAbsent, o.filePath, o.locked, isNew, dirtyNow, home])

  useEffect(() => {
    if (!canAutosave(state, { locked: o.locked })) return
    const t = window.setTimeout(() => void save(), AUTOSAVE_IDLE_MS)
    return () => window.clearTimeout(t)
  }, [o.text, state, o.locked, save])

  // Open: unsaved words from before K2 quit come back.
  useEffect(() => {
    mounted.current = true
    let off = false
    const { filePath, locked, saveNew } = live.current
    if (!locked && !saveNew) {
      void getDraft(home, filePath).then((d) => {
        if (off || !d || !mounted.current) return
        // Another server's, with no login on it: it isn't known whose it is.
        if (d.v !== DRAFT_VERSION && !home.own) return
        const cur = live.current
        if (cur.text !== cur.base) return // already typing: leave it
        // From the file as it is on the screen by now: it may have been read again since.
        const r = restoreDraft(d, cur.base, absentRef.current)
        if (!r) {
          void dropLeftover(d)
          return
        }
        void takeOver(home, d)
        restoredFrom.current = cur.base
        cur.setBase(cur.base) // A read that isn't drawn yet is no base of this text: its save is asked about.
        cur.setText(r.text)
        still.current = d.still ? r.text : null
        dispatch(d.still ? { type: 'failed', reason: 'it waits for the person' } : { type: 'restored' })
        setNotice({ kind: 'restored', ...(d.still ? { still: true } : {}) })
        if (r.kept.length) setMerge({ was: d.base, before: d.text, theirs: cur.base, merged: r.text, kept: r.kept })
      })
    }
    return () => {
      off = true
      mounted.current = false
    }
    // Once per file.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [o.filePath, home])

  const saveCopy = useCallback(async (): Promise<void> => {
    const { filePath, text } = live.current
    const held = heldRef.current !== null
    try {
      const path = await saveCopyBeside(own, filePath, text)
      setCopy(path !== null ? { path, text } : null)
      setNotice(path !== null ? { kind: 'copied', name: nameOf(path), held } : { kind: 'copy-failed', reason: EVERY_NAME_TAKEN, held })
    } catch (err) {
      if (isHostSwitchedError(err)) return
      setNotice({ kind: 'copy-failed', reason: failureReason(err), held })
    }
  }, [own])
  const onAction = useCallback(
    (id: SaveActionId): void => {
      const cur = live.current
      switch (id) {
        case 'retry':
        case 'replace-theirs':
          void save(true)
          return
        case 'save-copy':
          void saveCopy()
          return
        case 'open-copy':
          if (copy) cur.openFile?.(copy.path)
          return
        case 'save-again':
          absentRef.current = true
          void save()
          return
        case 'undo-restore':
          cur.setText(restoredFrom.current === cur.base ? null : restoredFrom.current)
          setNotice(null)
          setMerge(null)
          return
        case 'compare':
        case 'close-compare':
          setComparing(id === 'compare')
          setNotice((n) => (n?.kind === 'merged' ? { ...n, comparing: id === 'compare' } : n))
          return
        case 'undo-theirs':
          if (!merge) return
          heldRef.current = { disk: cur.base, now: cur.text }
          absentRef.current = merge.was === null
          cur.setBase(merge.was ?? '')
          cur.setText(merge.before)
          dispatch({ type: 'hold' })
          setComparing(false)
          setNotice({ kind: 'undone' })
          return
        case 'redo-merge': {
          const held = heldRef.current
          if (!merge || !held) return
          // What the undo took away, plus anything typed since.
          const m = merge3(merge.before, held.now, cur.text)
          const kept = m.text === merge.merged ? merge.kept : m.kept
          heldRef.current = null
          absentRef.current = false
          cur.setBase(held.disk)
          cur.setText(m.text === held.disk ? null : m.text)
          setMerge({ ...merge, before: cur.text, merged: m.text, kept })
          dispatch({ type: 'merged' })
          setNotice({ kind: 'merged', kept: kept.length, comparing: false })
          return
        }
        case 'use-theirs':
          replaced.current = cur.text
          if (merge) cur.setText(merge.theirs === cur.base ? null : merge.theirs)
          setComparing(false)
          setNotice({ kind: 'used-theirs' })
          return
        case 'undo-use-theirs':
          if (replaced.current !== null) cur.setText(replaced.current === cur.base ? null : replaced.current)
          setNotice(merge ? { kind: 'merged', kept: merge.kept.length, comparing: false } : null)
          return
        case 'reload':
          void daemonCliGet<{ content: string }>(cur.scope, 'fs/read-file', { path: cur.filePath })
            .then((r) => {
              if (!mounted.current) return
              live.current.setBase(r.content)
              live.current.setText(null)
              absentRef.current = false
              dispatch({ type: 'reset' })
              setNotice(null)
            })
            .catch(() => {
              /* the notice stays: Save a copy still keeps the words */
            })
          return
        case 'dismiss':
          setNotice(null)
          setComparing(false)
          setMerge(null)
      }
    },
    [save, saveCopy, merge, copy],
  )

  const saveNow = useCallback((): void => {
    const s = stateRef.current
    if (s.phase === 'conflict') {
      if (s.conflict === 'file_missing') onAction('save-again')
      return
    }
    void save()
  }, [save, onAction])

  const onBlur = useCallback((): void => {
    if (canAutosave(stateRef.current, { locked: live.current.locked })) void save()
  }, [save])

  const fileName = o.filePath.split('/').pop() || o.filePath
  const view = notice ? saveNoticeView(notice, fileName) : null
  return {
    state,
    status: copyStatus(saveStatus(state, { locked: o.locked, merged: notice?.kind === 'merged' }), copy !== null && copy.text === o.text),
    notice: view && (o.openFile ? view : { ...view, actions: view.actions.filter((a) => a.id !== 'open-copy') }),
    noticeKind: notice?.kind ?? null,
    onAction,
    saveNow,
    onBlur,
    merge: notice?.kind === 'merged' || notice?.kind === 'undone' || notice?.kind === 'restored' ? merge : null,
    comparing: comparing && merge !== null,
  }
}
