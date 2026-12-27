// Make a new, blank file of a kind (lib/doc-kinds.ts) in a folder on the
// room's server, then open it as a tab. No UI: the caller says what went
// wrong with the sentence that comes back.
//
//   - `fs/untitled-name` gives a free name, for every kind.
//   - A text kind, and a text template (a blank drawing, its exact text, line
//     endings kept): `fs/create-untitled {dir, ext, prefer, taken, content}`,
//     which takes that name or the next free one and never overwrites.
//   - A binary template (a blank deck): its bytes, `fs/upload-binary`.
//   - A board: `board/file/create {dir}`, which writes a whole board file.
//
// The server, the sign-in and the workspace are the ones at the press
// (lib/press.ts). If one of them changes before the file is made, nothing is
// written; if it changes while the file is made, no tab opens and the answer
// says where the file is.
//
// Each step that fails says which, in plain words, with the server's reason.
// None of them promises that nothing can be lost. A server that doesn't
// answer within 30 s is a failure too, and the request is given up. If it had
// gone out, it may have been done all the same: when the name isn't free any
// more, the answer says where to look. It is never opened then: a blank file
// looks like anybody's, and somebody else can have taken the name.

import type { Room } from '@/stores/room'
import { daemonCliPost } from '@/lib/daemon-cli'
import { PRODUCT_NAME } from '@/lib/brand'
import { isMacTmpPath } from '@/lib/remote-mac-tmp'
import { mayHaveLanded } from '@/lib/editor/save-model/write'
import type { ServerScope } from '@/kessel/server-scope'
import { takePress, type GoneReason, type Press } from '@/lib/press'
import { newExtension, type DocKind } from '@/lib/doc-kinds'
import { isPinnedTemplate, readTemplateBytes } from '@/lib/template-bytes'

export type BlankFileStep = 'cannot-make' | 'no-folder' | 'temporary-folder' | 'template-missing' | 'moved' | 'create' | 'name' | 'upload' | 'unknown' | 'open'

/** `told`: made, but not opened, since the window is elsewhere now: where it is. */
export type BlankFileResult = { ok: true; path: string; told?: string } | { ok: false; step: BlankFileStep; message: string }

/** Where the new file goes and opens. */
export interface BlankFileTarget {
  /** The folder on the room's server; none: the press's. */
  dir?: string
  /** The tab column it opens in; none: the press's. */
  group?: number
  /** Names of open tabs that aren't files yet, so the new name is free of them too. */
  taken?: readonly string[]
  /** One of the kind's extensions (a Code type); else its first. */
  extension?: string
  /** The press it is made for (lib/press.ts); none: taken now. */
  press?: Press
}

export type { Press }

/** A press without a folder of its own. */
export const pinPress = (room: Room): Press => takePress(room, { cwd: '', group: 0 })

/** Why it stopped, by what changed since the press. */
const STOPPED: Record<GoneReason, string> = {
  server: 'this window went to another server',
  workspace: 'this window went to another workspace',
  login: 'the sign-in here has changed',
  closed: 'its workspace was closed',
}

/** The text templates that ship with the app (lib/templates/text/), by file
 *  name, loaded only when asked, exactly as written (`?raw`, line endings
 *  kept). A template not in the folder is simply not here. Binary ones, in
 *  lib/templates/ itself: lib/template-bytes. */
const TEXT_TEMPLATES = import.meta.glob<string>('./templates/text/*', { query: '?raw', import: 'default' })

/** A text template's exact text, or null when it isn't in this copy of the app. */
export async function readTextTemplate(name: string): Promise<string | null> {
  const load = TEXT_TEMPLATES[`./templates/text/${name}`]
  if (!load) return null
  const text = await load()
  return (await isPinnedTemplate(`text/${name}`, new TextEncoder().encode(text))) ? text : null
}

/** How the templates are read; tests give their own. */
export interface TemplateReaders {
  readTextTemplate?: (name: string) => Promise<string | null>
  readBinaryTemplate?: (name: string) => Promise<Uint8Array | null>
}

/** How long each request may take before it counts as unanswered. */
export const BLANK_FILE_TIMEOUT_MS = 30_000

/** How long looking for a file that may have been made may take. */
const LOOK_TIMEOUT_MS = 10_000

/** The reason a request that got no answer gives. */
export const NO_ANSWER_REASON = 'the server didn’t answer'

class NoAnswer extends Error {}
/** Something changed since the press before the request went out. */
class Stopped extends Error {}

/** One request, given up after the time limit: also while it still waits its
 *  turn, so it never goes out later. One not sent yet is given up too when
 *  the press says something changed (it would go out under another sign-in,
 *  or for a closed workspace); one already sent is left to answer. */
function post<T>(scope: ServerScope, route: string, body: unknown, ms = BLANK_FILE_TIMEOUT_MS, onSent?: () => void, press?: Press): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const give = new AbortController()
    let out = false
    const timer = setTimeout(() => {
      give.abort(new NoAnswer())
      reject(new NoAnswer())
    }, ms)
    const stopListening = press?.onGone(() => {
      if (out) return
      give.abort(new Stopped())
      reject(new Stopped())
    })
    const sent = (): void => {
      out = true
      onSent?.()
    }
    // After the press is gone no further try goes out (a retry after a lost
    // connection, a replay after a new login); one under way may still answer.
    const mayTry = press ? () => press.gone() === null : undefined
    daemonCliPost<T>(scope, route, body, { signal: give.signal, onSent: sent, mayTry })
      .then(resolve, reject)
      .finally(() => {
        clearTimeout(timer)
        stopListening?.()
      })
  })
}

function reasonOf(err: unknown): string {
  // The client's own limit throws its CliTimeoutError.
  if (err instanceof NoAnswer || (err instanceof Error && err.name === 'CliTimeoutError')) return NO_ANSWER_REASON
  const raw = err instanceof Error ? err.message : typeof err === 'string' ? err : ''
  return raw.trim().replace(/[.\s]+$/, '') || 'no reason given'
}

function toBase64(bytes: Uint8Array): string {
  let bin = ''
  for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000))
  return btoa(bin)
}

/** Make a blank file of `kind` in `target.dir` and open it as a tab. */
export async function makeBlankFile(
  room: Room,
  kind: DocKind,
  target: BlankFileTarget,
  deps: TemplateReaders = {},
): Promise<BlankFileResult> {
  const press = target.press ?? takePress(room, { cwd: target.dir ?? '', group: target.group ?? 0 })
  const { dir = press.cwd, group = press.group } = target
  const taken = [...(target.taken ?? [])]
  const a = kind.phrase
  const ext = target.extension && kind.extensions.includes(target.extension) ? target.extension : newExtension(kind)
  const fail = (step: BlankFileStep, message: string): BlankFileResult => ({ ok: false, step, message })
  const missing = fail('template-missing', `Couldn’t make ${a}: its blank file is missing or damaged in this copy of the app.`)
  const make = kind.make
  if (!make) return fail('cannot-make', `${PRODUCT_NAME} can’t make ${a} here.`)
  const { scope, label, gone } = press
  const stopped = (): BlankFileResult | null => {
    const to = gone()
    return to && fail('moved', `Stopped before making ${a}: ${STOPPED[to]}.`)
  }
  const already = stopped()
  if (already) return already
  if (!/^(\/|[a-z]:[\\/]|\\\\)/i.test(dir)) return fail('no-folder', `Couldn’t make ${a}: there’s no folder open to put it in.`)
  // A remote room's folder that is really a temporary folder on this computer.
  if (scope.isRemote && isMacTmpPath(dir)) {
    return fail('temporary-folder', `Couldn’t make ${a} in ${dir}: that’s a temporary folder on this computer, not on the server.`)
  }

  // What is sent, and how it says that it failed.
  let send: (name: string) => Promise<{ path: string }>
  let step: BlankFileStep = 'create'
  let couldnt = `Couldn’t make ${a} in ${dir}`
  let sent = false
  const request = (route: string, body: unknown): Promise<{ path: string }> => post(scope, route, body, undefined, () => (sent = true), press)
  if ('board' in make) send = () => request('board/file/create', { dir })
  else if ('binaryTemplate' in make) {
    const bytes = await (deps.readBinaryTemplate ?? readTemplateBytes)(make.binaryTemplate).catch(() => null)
    if (!bytes) return missing
    step = 'upload'
    couldnt = `Couldn’t write ${a} to ${dir}`
    send = (name) => request('fs/upload-binary', { dir, filename: name, base64: toBase64(bytes) })
  } else {
    const content = 'content' in make ? make.content : await (deps.readTextTemplate ?? readTextTemplate)(make.textTemplate).catch(() => null)
    if (content === null) return missing
    send = (name) => request('fs/create-untitled', { dir, ext, prefer: name, taken, content })
  }

  const before = stopped()
  if (before) return before
  // A board's name is the server's own choice, by what is in the folder alone.
  const freeName = (ms?: number): Promise<{ name: string; path: string }> => post(scope, 'fs/untitled-name', { dir, ext, taken: 'board' in make ? [] : taken }, ms, undefined, press)
  let free: { name: string; path: string }
  try {
    free = await freeName()
  } catch (err) {
    return stopped() ?? (step === 'upload' ? fail('name', `Couldn’t find a free name for ${a} in ${dir}: ${reasonOf(err)}.`) : fail(step, `${couldnt}: ${reasonOf(err)}.`))
  }
  const between = stopped()
  if (between) return between

  let path: string
  try {
    path = (await send(free.name)).path
  } catch (err) {
    // Given up before it went out, because something changed: say what.
    if (!sent && (err instanceof Stopped || (err as Error | null)?.name === 'NoMoreTries')) return stopped() ?? fail(step, `${couldnt}: ${reasonOf(err)}.`)
    const failed = fail(step, `${couldnt}: ${reasonOf(err)}.`)
    if (!sent || !mayHaveLanded(err)) return failed
    // Not under another sign-in, nor for a workspace that is closed.
    const now = gone() ? null : await freeName(LOOK_TIMEOUT_MS).catch(() => null)
    if (now?.name === free.name) return failed
    const where = `look for ${free.name} in ${dir}${gone() ? ` on ${label}` : ''}`
    const answered = typeof (err as { status?: unknown } | null)?.status === 'number'
    return fail('unknown', answered ? `Couldn’t make ${a}: ${reasonOf(err)}. It may still be there: ${where}.` : `The server didn’t answer. It may still have made ${a}: ${where}.`)
  }

  if (gone()) return { ok: true, path, told: `Made ${path} on ${label}.` }
  try {
    room.tabs.getState().openFileAsTab(path, { group })
  } catch (err) {
    return fail('open', `Made ${path}, but couldn’t open it: ${reasonOf(err)}.`)
  }
  return { ok: true, path }
}
