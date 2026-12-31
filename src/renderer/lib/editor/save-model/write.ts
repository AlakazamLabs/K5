// The checked write (build-editors.md §3; wire-shapes "fs/write-file
// expect"): every save sends `expect`, the SHA-256 (64 lowercase hex) of the
// text K2 last read (fs/read-file's content is the file's UTF-8 as is, so its
// hash is the file's), or "absent" for a file K2 saw missing. On a mismatch
// nothing is written and the daemon answers 409 {code, current?}:
//   file_changed  another save landed; current {sha256, content?}
//   file_missing  the file is gone
//   file_exists   it expected none and one is there; current as above
// An App guest gets the hash only (no content), so K2 can't merge for them.

import type { Author } from '@/lib/author'
import { knownReason } from '@/lib/known-reason'
import { WHY_STOPPED } from '@/lib/sign-in-words'
import { daemonCliPost } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'
import { clearDraft, putDraft, type DraftHome } from './drafts'
import type { ConflictCode } from './reducer'
import { PRODUCT_NAME } from '@/lib/brand'
import { sha256Bytes } from '@/lib/sha256'
import { unansweredWrites, writerOf } from './unanswered'

export const EXPECT_ABSENT = 'absent'

export async function sha256Hex(text: string): Promise<string> {
  const bytes = new TextEncoder().encode(text)
  // None on a page without a secure connection (a server over plain http).
  const subtle = globalThis.crypto?.subtle as SubtleCrypto | undefined
  if (!subtle) return sha256Bytes(bytes)
  const digest = await subtle.digest('SHA-256', bytes)
  return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, '0')).join('')
}

/** `expect` for a base: its hash, or "absent" when K2 saw no file. */
export const expectFor = async (base: string | null): Promise<string> => (base === null ? EXPECT_ABSENT : sha256Hex(base))

export interface CurrentFile {
  sha256: string
  /** Missing for an App guest, or when the daemon couldn't read it as text. */
  content?: string
}

export type WriteResult = { ok: true } | { ok: false; code: ConflictCode; current: CurrentFile | null }

const CODES: readonly string[] = ['file_changed', 'file_missing', 'file_exists']

/** A refusal of the disk check, or null for any other error. */
export function conflictOf(err: unknown): { code: ConflictCode; current: CurrentFile | null } | null {
  if (!err || typeof err !== 'object') return null
  const e = err as { status?: number; code?: string | null; body?: unknown }
  if (e.status !== 409 || !e.code || !CODES.includes(e.code)) return null
  const body = (e.body ?? {}) as { current?: { sha256?: unknown; content?: unknown } }
  const c = body.current
  const current = c && typeof c.sha256 === 'string' ? { sha256: c.sha256, ...(typeof c.content === 'string' ? { content: c.content } : {}) } : null
  return { code: e.code as ConflictCode, current }
}

/** How long a write may take: 30 s, and a second for every 64 KiB of the
 *  text, so a big file over a slow line still gets there. */
export function writeTimeoutMs(text: string): number {
  return 30_000 + Math.ceil(new TextEncoder().encode(text).length / 65_536) * 1000
}

/** Refusals of this window's own: nothing was sent. */
const NEVER_SENT: ReadonlySet<string> = new Set(['HostSwitchedError', 'RecoveringError', 'NoMoreTries', 'ServerRemovedError', 'ViewOnlyWriteError', 'RoomWriteRefusedError', 'HomeWriteRefusedError', 'HomeKeyOnlyError', 'NotTheAuthorError'])

/** No answer came (given up, the line broke), or only a gateway's. */
export const noAnswer = (err: unknown): boolean => {
  const status = (err as { status?: unknown } | null)?.status
  return typeof status !== 'number' || status >= 500
}

/** The write may have landed all the same. */
export const mayHaveLanded = (err: unknown): boolean => !(err instanceof Error && NEVER_SENT.has(err.name)) && noAnswer(err)

/** What is known of a write once it has left: whose, and where to. */
export interface Sent {
  key: string
  by: Author
}
/** Did it leave, and nobody said what became of it? An earlier try can have
 *  landed though the last one was refused here. */
export const leftUnanswered = (sent: Sent | null, err: unknown): sent is Sent => sent !== null && noAnswer(err)

/** By server and file: the hashes of texts sent whose writes may have landed. */
const unanswered = unansweredWrites<string>()

/** Write `text` to `path` only if the file is still `base` (null: still absent).
 *  Resolves to the disk check's refusal; throws any other failure. A file that
 *  holds this text already is written; one that holds what an earlier write of
 *  ours put there, unanswered, is written from that. */
export async function writeChecked(scope: ServerScope, path: string, text: string, base: string | null): Promise<WriteResult> {
  let sent: Sent | null = null
  // Right before it leaves: before that somebody else could still sign in, or
  // the window go to another server.
  const onSent = (): void => void (sent = { key: `${scope.connectionKey}\n${path}`, by: writerOf(scope) })
  let expect = await expectFor(base)
  for (let again = false; ; again = true) {
    sent = null
    try {
      await daemonCliPost(scope, 'fs/write-file', { path, content: text, expect }, { timeoutMs: writeTimeoutMs(text), onSent })
    } catch (err) {
      const c = conflictOf(err)
      const it = sent as Sent | null
      if (!c) {
        if (leftUnanswered(it, err)) unanswered.add(it.key, await sha256Hex(text), it.by)
        throw err
      }
      const there = c.current?.sha256
      if (there === undefined || there !== (await sha256Hex(text))) {
        if (again || there === undefined || it === null || !unanswered.of(it.key, it.by).includes(there)) return { ok: false, ...c }
        expect = there
        continue
      }
    }
    const it = sent as Sent | null
    if (it !== null) unanswered.answered(it.key, it.by)
    return { ok: true }
  }
}

/** How a leave write ended: written, or kept as a draft because the disk
 *  check refused it (`code`) or the write failed (`error`). */
export type LeaveResult =
  | { written: true }
  | { written: false; code: ConflictCode; error?: undefined; /** This computer has the draft. */ kept: boolean }
  | { written: false; code: null; error: unknown; kept: boolean }

/** The tab closed (or the workspace switched) with unsaved words: the same
 *  checked write. If it lands the draft goes; if not (an outside save, a
 *  missing file, any failure) nothing is overwritten and the words stay as
 *  this computer's draft, so the file's next open in the editor frame brings
 *  them back. Resolves to what happened, so the caller can say so. */
export async function leaveWrite(scope: ServerScope, home: DraftHome, path: string, text: string, base: string | null): Promise<LeaveResult> {
  let refused: { code: ConflictCode } | { code: null; error: unknown }
  try {
    const r = await writeChecked(scope, path, text, base)
    if (r.ok) {
      await clearDraft(home, path)
      return { written: true }
    }
    refused = { code: r.code }
  } catch (error) {
    refused = { code: null, error }
  }
  return { written: false, ...refused, kept: await putDraft(home, path, text, base) }
}

/** Why a write failed, in words for the bar ("Couldn't save README.md: <reason>."). */
export function failureReason(err: unknown): string {
  const known = knownReason(err)
  if (known !== null) return known
  const clean = textOf(err).trim().replace(/[.\s]+$/, '')
  if (!clean) return 'the server refused it'
  return clean.charAt(0).toLowerCase() + clean.slice(1)
}
const textOf = (err: unknown): string => (err instanceof Error ? err.message : String(err ?? ''))

/** What to do after the second failure, for the bar's muted line. */
export function failureHint(reason: string): string {
  if (reason === WHY_STOPPED.nobody) return 'Sign in, then Retry. Your text stays here.'
  if (reason === WHY_STOPPED.someone) return 'Save a copy, or sign in as yourself and Retry. Your text stays here.'
  if (reason === WHY_STOPPED.unsure) return 'Retry, or save a copy. Your text stays here.'
  if (reason === 'the drive is full') return 'Free up some space, then try again. Your text stays here.'
  if (reason === `${PRODUCT_NAME} isn’t allowed to write it`) return 'Check who can write the file, or save a copy. Your text stays here.'
  if (reason === 'the drive is read-only') return 'Save a copy somewhere you can write. Your text stays here.'
  if (reason.startsWith('the server')) return 'Check the connection, then try again. Your text stays here.'
  return 'Try again, or save a copy. Your text stays here.'
}
