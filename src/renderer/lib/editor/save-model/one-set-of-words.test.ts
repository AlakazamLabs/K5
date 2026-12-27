// Every save notice, in the viewer, the editors and the live editor, calls it
// the same: "your text" (never "your words"), and a file that "was changed".

import { describe, expect, it } from 'vitest'
import { liveNoticeView, type EditorLiveNotice } from '@/lib/editor/live/live-notices'
import { saveNoticeView, type SaveNotice, type SaveNoticeView } from './notices'
import { saveStatus, INITIAL_SAVE, type ConflictCode } from './reducer'
import { failureHint } from './write'

const REASONS = ['the drive is full', 'the drive is read-only', 'the server didn’t answer', 'something else']
const SAVES: SaveNotice[] = [
  ...REASONS.flatMap((reason): SaveNotice[] => [{ kind: 'failed', reason, second: false }, { kind: 'failed', reason, second: true }, { kind: 'copy-failed', reason }, { kind: 'copy-failed', reason, held: true }]),
  { kind: 'restored' },
  { kind: 'merged', kept: 1, comparing: false },
  { kind: 'undone' },
  { kind: 'used-theirs' },
  { kind: 'missing' },
  { kind: 'unmergeable' },
  { kind: 'copied', name: 'b.md' },
  { kind: 'copied', name: 'b.md', held: true },
]
const LIVE: EditorLiveNotice[] = [
  { kind: 'merged', comparing: false },
  { kind: 'undid-theirs' },
  { kind: 'used-theirs' },
  { kind: 'theirs-gone', comparing: false },
  { kind: 'missing' },
  { kind: 'save-failed', reason: 'the drive is full' },
  { kind: 'save-refused' },
  { kind: 'refused-copied', name: 'b.md' },
  { kind: 'refused-copy-failed', reason: 'the drive is full' },
  { kind: 'declined', message: 'It isn’t text' },
]
const said = (v: SaveNoticeView<string>): string => [v.title, v.line ?? '', ...v.actions.flatMap((a) => [a.label, a.hint ?? ''])].join(' | ')

describe('one set of words', () => {
  it('guard: no save notice says "your words" or "on disk"', () => {
    const all = [
      ...SAVES.map((n) => said(saveNoticeView(n, 'a.md'))),
      ...LIVE.map((n) => said(liveNoticeView(n, 'a.md') as SaveNoticeView<string>)),
      ...REASONS.map(failureHint),
      ...(['file_changed', 'file_missing', 'file_exists'] as ConflictCode[]).map((conflict) => saveStatus({ ...INITIAL_SAVE, phase: 'conflict', dirty: true, conflict })?.word ?? ''),
    ]
    expect(all.filter((t) => /\b(your|unsaved) words\b|on disk/i.test(t))).toEqual([])
  })
})
