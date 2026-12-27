// Settings → Multiplayer as a person sees it: apps in groups, each with the
// kinds of file it opens. Worked out from the server's cores
// (multiplayer-cores-api.ts), never from a fixed list: a core's `view` says
// which group it is in, and one this client doesn't know is an app of its own,
// in its group, under the server's name.

import type { DocCore, DocCores, MultiplayerWrite } from './multiplayer-cores-api'

export type AppGroupId = 'together' | 'board' | 'agents' | 'other'
export type AppIcon = 'document' | 'code' | 'board' | 'slides' | 'timeline' | 'cad' | 'file'

/** One switch under an app: a type of a core, or the whole core on a server
 *  without types. */
export interface AppPart {
  core: string
  /** Null: the core itself. */
  type: string | null
  name: string
  extensions: string[]
  /** Its files open in multiplayer: the core is on, and the type isn't off. */
  on: boolean
  /** Board files open in a tab: a setting of its own, the owner's. */
  boardFiles?: boolean
  /** Where the files are that somebody may look for here. */
  line?: string
}

export interface MultiplayerApp {
  id: string
  name: string
  line: string
  icon: AppIcon
  /** Several kinds of file behind one switch: the server can't tell them apart. */
  oneSwitch: boolean
  cores: DocCore[]
  parts: AppPart[]
}

export interface AppGroup {
  id: AppGroupId
  title: string
  hint: string
  apps: MultiplayerApp[]
}

/** Our own words for the apps we know. `parts`: names for the cores of an app
 *  that has several, where the server has no types to name. `kinds`: one core
 *  with several kinds of file. */
const KNOWN: ReadonlyArray<{ id: string; cores: readonly string[]; name: string; line: string; icon: AppIcon; parts?: Record<string, string>; kinds?: boolean }> = [
  { id: 'document', cores: ['markdown'], name: 'Document', line: 'Notes and pages in Markdown.', icon: 'document' },
  { id: 'text', cores: ['text'], name: 'Text or code', line: 'Plain text, tables, web pages, data and code.', icon: 'code', kinds: true },
  { id: 'board', cores: ['board'], name: 'Board', line: 'One person at a time for now. Off hides your boards; they are kept.', icon: 'board' },
  { id: 'slides', cores: ['slides'], name: 'Slides', line: 'Read and edit.', icon: 'slides' },
  { id: 'timeline', cores: ['timeline'], name: 'Video timeline', line: 'Clips and tracks.', icon: 'timeline', kinds: true },
  { id: 'cad', cores: ['cad', 'blend', 'fab'], name: 'CAD and 3D', line: 'Drawings, 3D scenes and circuit boards.', icon: 'cad', parts: { cad: 'Drawings', blend: '3D scenes', fab: 'Circuit boards' } },
  { id: 'any-file', cores: ['any-file'], name: 'All other files', line: 'Images, PDFs, office files and the rest.', icon: 'file', kinds: true },
]

/** Kinds a person may look for under another app, and the app they are under. */
const ELSEWHERE: ReadonlyArray<{ core: string; type: string; what: string; app: string }> = [
  { core: 'text', type: 'tables', what: 'Spreadsheet files', app: 'any-file' },
  { core: 'any-file', type: 'documents', what: 'Markdown files', app: 'document' },
]

const GROUPS: ReadonlyArray<Omit<AppGroup, 'apps'>> = [
  { id: 'together', title: 'Work together live', hint: 'Everyone types in the same file at the same time.' },
  { id: 'board', title: 'Whiteboard', hint: 'A canvas for you and your agents.' },
  { id: 'agents', title: 'Agents work in these files', hint: 'Your agent reads them, and edits them where it says so.' },
  // "The usual way" is what off means on this page: on is what this line says.
  { id: 'other', title: 'All other files', hint: 'On adds who’s here, a lock and versions beside the file.' },
]

export function groupOfCore(core: Pick<DocCore, 'id' | 'view'>): AppGroupId {
  if (core.id === 'any-file') return 'other'
  if (core.view === 'live') return 'together'
  if (core.view === 'garden') return 'board'
  return 'agents'
}

/** Does this core have a switch per type, or one for the whole core? A
 *  Garden's hides it, which is no type of file. Off is off for people and
 *  agents either way. */
export function byType(core: Pick<DocCore, 'types' | 'view' | 'typeSwitches'>): boolean {
  return core.view !== 'garden' && core.typeSwitches !== false && !!core.types && core.types.length > 0
}

function partsOf(core: DocCore, name: string, boardFiles: boolean | null): AppPart[] {
  if (!byType(core)) {
    const whole: AppPart = { core: core.id, type: null, name, extensions: core.types?.flatMap((t) => t.extensions) ?? [], on: core.on }
    // Boards are on and their files don't open in a tab: two answers, until
    // somebody makes them one.
    if (core.view !== 'garden' || !core.on || boardFiles !== false) return [whole]
    return [{ ...whole, name: 'Boards', extensions: [] }, { ...whole, name: 'Board files in a tab', on: false, boardFiles: true }]
  }
  // A type that is on under a core that is off: off, as what happens to its files.
  return core.types!.map((t) => ({ core: core.id, type: t.id, name: t.name, extensions: t.extensions, on: core.on && t.on }))
}

/** What a click writes: these parts on or off. On a server with types, a
 *  whole app is its types, and the core stays on; off is off for people and
 *  agents. A type turned on while its core is off brings the core back with
 *  its other types off. */
export function writeFor(app: Pick<MultiplayerApp, 'cores'>, parts: readonly AppPart[], on: boolean): MultiplayerWrite {
  const w: MultiplayerWrite = {}
  if (parts.some((p) => p.boardFiles)) w.boardFiles = on
  for (const core of app.cores) {
    const mine = parts.filter((p) => p.core === core.id && !p.boardFiles)
    if (mine.length === 0) continue
    if (!byType(core)) {
      if (core.on !== on) w.cores = { ...w.cores, [core.id]: on }
      continue
    }
    const asked = new Set(mine.map((p) => p.type))
    const off = core.types!.filter((t) => (asked.has(t.id) ? !on : !core.on || !t.on)).map((t) => t.id)
    if (on && !core.on) w.cores = { ...w.cores, [core.id]: true }
    w.typesOff = { ...w.typesOff, [core.id]: off }
  }
  return w
}

/** The groups with something in them, in our order; the apps we know first,
 *  then the server's others in its order. */
export function appGroups(data: Pick<DocCores, 'cores'> & { boardFilePreview?: boolean | null }): AppGroup[] {
  const files = data.boardFilePreview ?? null
  const left = new Map(data.cores.map((c) => [c.id, c]))
  const apps: Array<MultiplayerApp & { group: AppGroupId }> = []
  for (const k of KNOWN) {
    // Several cores are one app only while they stand in one group.
    const cores = k.cores.map((id) => left.get(id)).filter((c): c is DocCore => c !== undefined)
    if (cores.length === 0) continue
    const group = groupOfCore(cores[0])
    const same = cores.filter((c) => groupOfCore(c) === group)
    for (const c of same) left.delete(c.id)
    apps.push({ id: k.id, name: k.name, line: k.line, icon: k.icon, group, oneSwitch: !!k.kinds && !same.some(byType), cores: same, parts: same.flatMap((c) => partsOf(c, k.parts?.[c.id] ?? k.name, files)) })
  }
  for (const c of left.values()) apps.push({ id: c.id, name: c.name, line: c.description, icon: 'file', group: groupOfCore(c), oneSwitch: false, cores: [c], parts: partsOf(c, c.name, files) })
  for (const e of ELSEWHERE) {
    const there = apps.find((a) => a.id === e.app)
    const part = apps.flatMap((a) => a.parts).find((p) => p.core === e.core && p.type === e.type)
    if (there && part) part.line = `${e.what} are under ${there.name}.`
  }
  return GROUPS.map((g) => ({ ...g, apps: apps.filter((a) => a.group === g.id).map(({ group: _, ...a }) => a) })).filter((g) => g.apps.length > 0)
}

/** An app's own switch. */
export function appState(app: Pick<MultiplayerApp, 'parts'>): boolean | 'mixed' {
  const on = app.parts.filter((p) => p.on).length
  return on === 0 ? false : on === app.parts.length ? true : 'mixed'
}

/** The line of an app with several kinds: "5 of 6 on.", "All on.", "All off." */
export function countLine(app: Pick<MultiplayerApp, 'parts'>): string {
  const on = app.parts.filter((p) => p.on).length
  return on === app.parts.length ? 'All on.' : on === 0 ? 'All off.' : `${on} of ${app.parts.length} on.`
}

/** ".js .ts .py .rs .sh…": the first few, as they are typed. */
export function extensionsLine(extensions: readonly string[], most = 4): string {
  const shown = extensions.slice(0, most).map((e) => `.${e}`).join(' ')
  return extensions.length > most ? `${shown}…` : shown
}
