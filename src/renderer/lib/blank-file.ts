// Make a new, blank file of a kind (lib/doc-kinds.ts) in a folder on the
// room's server, then open it as a tab. No UI: the caller says what went
// wrong with the sentence that comes back.
//
//   - A text kind: `fs/create-untitled {dir, ext, prefer, taken, content}`,
//     which picks a free name and never overwrites.
//   - A text template (a blank drawing): `fs/create-untitled` with the
//     template's exact text, line endings kept.
//   - A binary template (a blank deck): its bytes, `fs/untitled-name` for a
//     free name, then `fs/upload-binary`.
//   - A board: `board/file/create {dir}`, which writes a whole board file.
//
// Each step that fails says which, in plain words, with the server's reason.
// None of them promises that nothing can be lost.

import type { Room } from '@/stores/room'
import { daemonCliPost } from '@/lib/daemon-cli'
import { PRODUCT_NAME } from '@/lib/brand'
import { isRemoteMacTmpPath } from '@/lib/remote-mac-tmp'
import { newExtension, type DocKind } from '@/lib/doc-kinds'
import { readTemplateBytes } from '@/lib/template-bytes'

export type BlankFileStep = 'cannot-make' | 'temporary-folder' | 'template-missing' | 'create' | 'name' | 'upload' | 'open'

export type BlankFileResult = { ok: true; path: string } | { ok: false; step: BlankFileStep; message: string }

/** Where the new file goes and opens. */
export interface BlankFileTarget {
  /** The folder on the room's server. */
  dir: string
  /** The tab column it opens in. */
  group: number
  /** Names of open tabs that aren't files yet, so the new name is free of them too. */
  taken?: readonly string[]
}

/** The text templates that ship with the app (lib/templates/text/), by file
 *  name, loaded only when asked, exactly as written (`?raw`, line endings
 *  kept). A template not in the folder is simply not here. Binary ones, in
 *  lib/templates/ itself: lib/template-bytes. */
const TEXT_TEMPLATES = import.meta.glob<string>('./templates/text/*', { query: '?raw', import: 'default' })

/** A text template's exact text, or null when it isn't in this copy of the app. */
export async function readTextTemplate(name: string): Promise<string | null> {
  const load = TEXT_TEMPLATES[`./templates/text/${name}`]
  return load ? load() : null
}

/** How the templates are read; tests give their own. */
export interface TemplateReaders {
  readTextTemplate?: (name: string) => Promise<string | null>
  readBinaryTemplate?: (name: string) => Promise<Uint8Array | null>
}

function reasonOf(err: unknown): string {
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
  const { dir, group } = target
  const taken = [...(target.taken ?? [])]
  const a = kind.phrase
  const missing: BlankFileResult = { ok: false, step: 'template-missing', message: `Couldn’t make ${a}: its blank file is missing or damaged in this copy of the app.` }
  if (!kind.make) return { ok: false, step: 'cannot-make', message: `${PRODUCT_NAME} can’t make ${a} here.` }
  // A remote room's folder that is really a temporary folder on this computer.
  if (room.scope.isRemote && isRemoteMacTmpPath(dir)) {
    return { ok: false, step: 'temporary-folder', message: `Couldn’t make ${a} in ${dir}: that’s a temporary folder on this computer, not on the server.` }
  }

  let path: string
  const make = kind.make
  if ('board' in make) {
    try {
      path = (await daemonCliPost<{ path: string }>(room.scope, 'board/file/create', { dir })).path
    } catch (err) {
      return { ok: false, step: 'create', message: `Couldn’t make ${a} in ${dir}: ${reasonOf(err)}.` }
    }
  } else if ('content' in make || 'textTemplate' in make) {
    let content: string | null = 'content' in make ? make.content : null
    if ('textTemplate' in make) {
      try {
        content = await (deps.readTextTemplate ?? readTextTemplate)(make.textTemplate)
      } catch {
        content = null
      }
      if (content === null) return missing
    }
    try {
      path = (
        await daemonCliPost<{ path: string }>(room.scope, 'fs/create-untitled', {
          dir,
          ext: newExtension(kind),
          prefer: `Untitled.${newExtension(kind)}`,
          taken,
          content,
        })
      ).path
    } catch (err) {
      return { ok: false, step: 'create', message: `Couldn’t make ${a} in ${dir}: ${reasonOf(err)}.` }
    }
  } else {
    let bytes: Uint8Array | null
    try {
      bytes = await (deps.readBinaryTemplate ?? readTemplateBytes)(make.binaryTemplate)
    } catch {
      bytes = null
    }
    if (!bytes) return missing
    let name: string
    try {
      name = (await daemonCliPost<{ name: string }>(room.scope, 'fs/untitled-name', { dir, ext: newExtension(kind), taken })).name
    } catch (err) {
      return { ok: false, step: 'name', message: `Couldn’t find a free name for ${a} in ${dir}: ${reasonOf(err)}.` }
    }
    try {
      path = (await daemonCliPost<{ path: string }>(room.scope, 'fs/upload-binary', { dir, filename: name, base64: toBase64(bytes) })).path
    } catch (err) {
      return { ok: false, step: 'upload', message: `Couldn’t write ${a} to ${dir}: ${reasonOf(err)}.` }
    }
  }

  try {
    room.tabs.getState().setActiveGroup(group)
    room.tabs.getState().openFileAsTab(path)
  } catch (err) {
    return { ok: false, step: 'open', message: `Made ${path}, but couldn’t open it: ${reasonOf(err)}.` }
  }
  return { ok: true, path }
}
