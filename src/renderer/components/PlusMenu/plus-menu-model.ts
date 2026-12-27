// What the + panel lists, and how typing finds it. Pure: the panel draws
// these entries, the openers (the tab bar's +, the Desktop dock's +) give the
// facts (presets, gates, the Changes state), and the pick goes to
// runPlusPick by the entry's id.
//
// Columns: Agents (the enabled presets in the person's order, the default
// marked with ⇧⌘T), Apps (Terminal, Browser, Design, Board where the server
// has it, Mobile, Desktop, Changes, then the dock's drawer apps) and New file
// (the file kinds of lib/doc-kinds.ts by group: Write, Draw, Present; a kind
// with several types unfolds). Typing turns every column into one flat list
// of what matches.

import type { ReactNode } from 'react'
import type { AgentPreset } from '@/stores/presets'
import type { ChangesMenuState } from '@/stores/git-changes'
import { DOC_KIND_GROUPS, type DocKind } from '@/lib/doc-kinds'

export type PlusColumnId = 'agents' | 'apps' | 'files'

/** The built-in glyphs the panel knows how to draw. */
export type PlusGlyph = 'terminal' | 'browser' | 'design' | 'mobile' | 'desktop' | 'changes'

export type PlusIcon = { glyph: PlusGlyph } | { preset: { label: string; emoji: string | null } } | { kind: DocKind['icon'] } | { node: ReactNode }

export interface PlusEntry {
  /** What the pick runs (`terminal`, `new-file`, `preset:<id>`, `app:<x>` …). */
  id: string
  column: PlusColumnId
  label: string
  icon?: PlusIcon
  /** A key chord label ("⌘T"), only where that chord works. */
  shortcut?: string
  /** Plain words at the right ("open in sandbox"). Hides the shortcut. */
  hint?: string
  /** "Beta" draws the shared Beta tag. */
  badge?: string
  /** Hover words; on a greyed row, why. */
  tooltip?: string
  /** False: greyed and not pickable. */
  enabled?: boolean
  /** Greyed but still pickable (Changes in a folder without git). */
  muted?: boolean
  /** A hairline above this row (the dock's drawer apps). */
  groupStart?: boolean
  /** The default agent (Enter and ⇧⌘T open it). */
  isDefault?: boolean
  /** File extensions it stands for, without the dot. */
  extensions?: readonly string[]
  /** Other names people call it by (shown at the right when they matched). */
  names?: readonly string[]
  /** Words that find it but are never shown (other companies' names). */
  searchOnly?: readonly string[]
  /** The heading of the group this row starts (New file: Write, Draw, Present). */
  subgroup?: string
  /** The extension shown at the right (".md"). */
  ext?: string
  /** It unfolds into its types (Code ›) instead of opening anything. */
  unfolds?: boolean
  /** The row it unfolds under: shown only while that one is open. */
  parent?: string
  /** A new file of this kind opens in multiplayer. */
  multiplayer?: boolean
  /** What a pick makes: a blank file of this kind (and type). */
  make?: { kindId: string; extension?: string }
  /** Its core is off here: a pick says this instead of making a file. */
  coreOff?: string
}

export interface PlusColumn {
  id: PlusColumnId
  title: string
  /** A key chord label beside the heading (New file's ⌘N). */
  shortcut?: string
  entries: PlusEntry[]
}

export interface PlusMenuInput {
  presets: readonly AgentPreset[]
  defaultPresetId: string | null
  /** Option is held where a sandbox is possible: presets say so and lose ⇧⌘T. */
  sandboxHint: boolean
  changes: ChangesMenuState
  mobile: boolean
  desktop: boolean
  /** The chord labels, each only where that chord works from here; null hides it. */
  chords: { terminal: string | null; newFile: string | null; defaultAgent: string | null; mobile: string | null }
  /** More apps at the end of the Apps column (the dock's drawer apps). */
  extraApps?: ReadonlyArray<{ id: string; label: string; icon?: ReactNode }>
  /** The New file column: the kinds that can be made here, and whether each
   *  opens in multiplayer. Null: no column (a room that can't write files). */
  newFiles?: { kinds: readonly DocKind[]; multiplayer: (kind: DocKind) => boolean; coreOff?: (kind: DocKind) => string | null } | null
}

const CHANGES_TOOLTIP: Record<Exclude<ChangesMenuState, 'changes'>, string> = {
  checking: 'Checking…',
  clean: 'No changes to review',
  'not-repo': 'Not a git repository. Click to open Changes and initialize one.',
  'not-repo-legacy': 'Not a git repository',
  'no-git': 'Git is not available on this server',
  error: 'Could not check for changes',
}

/** The Changes row. Always listed, in one place, so the panel never grows or
 *  shifts when the git answer lands: greyed with a tip until there is
 *  something to review, then active in place. In a folder that isn't a repo
 *  yet it looks greyed but a click still opens the tab, which offers to
 *  initialize one. */
export function changesEntry(state: ChangesMenuState): PlusEntry {
  const entry: PlusEntry = { id: 'changes', column: 'apps', label: 'Changes', icon: { glyph: 'changes' }, names: ['git', 'diff', 'review'] }
  if (state === 'changes') return entry
  entry.tooltip = CHANGES_TOOLTIP[state]
  if (state === 'not-repo') entry.muted = true
  else entry.enabled = false
  return entry
}

/** Who makes an agent, by its command's first word, so typing the maker
 *  finds it. Search words only: a maker's name is never shown in the panel.
 *  Only well-known ones; any other agent is found by name and command. */
export const AGENT_MAKERS: Readonly<Record<string, string>> = {
  claude: 'Anthropic',
  codex: 'OpenAI',
  gemini: 'Google',
  copilot: 'GitHub',
  grok: 'xAI',
  agy: 'Google',
}

function agentNames(preset: AgentPreset): { names: string[]; searchOnly: string[] } {
  const cmd = preset.command.trim().split(/\s+/)[0] ?? ''
  const base = cmd.split('/').pop() ?? ''
  const names: string[] = []
  if (base && normalize(base) !== normalize(preset.label)) names.push(base)
  const maker = AGENT_MAKERS[base.toLowerCase()]
  return { names, searchOnly: maker ? [maker] : [] }
}

/** The panel's columns for these facts. */
export function buildPlusColumns(input: PlusMenuInput): PlusColumn[] {
  const agents: PlusEntry[] = []
  for (const preset of input.presets) {
    if (preset.enabled === 0) continue
    const isDefault = preset.id === input.defaultPresetId
    agents.push({
      id: `preset:${preset.id}`,
      column: 'agents',
      label: preset.label,
      icon: { preset: { label: preset.label, emoji: preset.icon } },
      shortcut: !input.sandboxHint && isDefault ? (input.chords.defaultAgent ?? undefined) : undefined,
      hint: input.sandboxHint ? 'open in sandbox' : undefined,
      badge: input.sandboxHint ? 'Beta' : undefined,
      isDefault,
      ...agentNames(preset),
    })
  }
  const apps: PlusEntry[] = [
    { id: 'terminal', column: 'apps', label: 'Terminal', icon: { glyph: 'terminal' }, shortcut: input.chords.terminal ?? undefined, names: ['shell', 'console', 'bash', 'zsh'] },
    { id: 'browser', column: 'apps', label: 'Browser', icon: { glyph: 'browser' }, names: ['web', 'website', 'internet'] },
    { id: 'design', column: 'apps', label: 'Design', icon: { glyph: 'design' } },
  ]
  if (input.mobile) apps.push({ id: 'mobile', column: 'apps', label: 'Mobile', icon: { glyph: 'mobile' }, shortcut: input.chords.mobile ?? undefined, names: ['phone', 'simulator'] })
  // This server machine's screen, where the server has the routes.
  if (input.desktop) apps.push({ id: 'desktop', column: 'apps', label: 'Desktop', badge: 'Beta', icon: { glyph: 'desktop' }, names: ['remote desktop', 'screen'] })
  apps.push(changesEntry(input.changes))
  // The dock's own side panels, under a small heading of their own (as New
  // file's Write and Draw).
  ;(input.extraApps ?? []).forEach((app, i) => {
    apps.push({ id: app.id, column: 'apps', label: app.label, icon: app.icon === undefined ? undefined : { node: app.icon }, subgroup: i === 0 ? 'Side panels' : undefined })
  })
  const columns: PlusColumn[] = [
    { id: 'agents', title: 'Agents', entries: agents },
    { id: 'apps', title: 'Apps', entries: apps },
  ]
  if (input.newFiles) {
    const entries = newFileEntries(input.newFiles.kinds, input.newFiles.multiplayer, input.newFiles.coreOff)
    if (entries.length > 0) columns.push({ id: 'files', title: 'New file', shortcut: input.chords.newFile ?? undefined, entries })
  }
  return columns
}

/** The New file column's rows: each group with its kinds, in list order; an
 *  empty group isn't there. A kind with named extensions, or with kinds
 *  under it, unfolds into one row per type. */
export function newFileEntries(kinds: readonly DocKind[], multiplayer: (kind: DocKind) => boolean, coreOff: (kind: DocKind) => string | null = () => null): PlusEntry[] {
  /** A kind whose core is off: greyed but pickable, its words as the tip. */
  const off = (k: DocKind): Pick<PlusEntry, 'coreOff' | 'muted' | 'tooltip'> => {
    const line = coreOff(k)
    return line ? { coreOff: line, muted: true, tooltip: line } : {}
  }
  const out: PlusEntry[] = []
  for (const group of DOC_KIND_GROUPS) {
    const inGroup = kinds.filter((k) => k.group === group.id && !k.under)
    inGroup.forEach((kind, i) => {
      const names = kind.extensionNames ?? {}
      const under = kinds.filter((k) => k.under === kind.id)
      const typed = Object.keys(names).filter((e) => kind.extensions.includes(e))
      const unfolds = typed.length > 0 || under.length > 0
      const id = `new:${kind.id}`
      const ownNames = new Set(Object.values(names).map((n) => n.toLowerCase()))
      // Its words, less its types' own names: "code" finds each type too.
      const words = kind.searchWords.filter((w) => !ownNames.has(w.toLowerCase()) && !kind.extensions.includes(w.toLowerCase()))
      out.push({
        id,
        column: 'files',
        label: kind.name,
        icon: { kind: kind.icon },
        badge: kind.badge,
        subgroup: i === 0 ? group.title : undefined,
        ext: !unfolds && kind.extensions.length === 1 ? `.${kind.extensions[0]}` : undefined,
        unfolds: unfolds || undefined,
        multiplayer: multiplayer(kind),
        names: words,
        extensions: unfolds ? [] : kind.extensions,
        searchOnly: kind.productSearchWords,
        make: unfolds ? undefined : { kindId: kind.id },
        ...off(kind),
      })
      for (const e of typed) {
        out.push({
          id: `${id}:${e}`,
          column: 'files',
          label: names[e],
          icon: { kind: kind.icon },
          ext: `.${e}`,
          parent: id,
          multiplayer: multiplayer(kind),
          names: [names[e], ...words],
          extensions: [e],
          make: { kindId: kind.id, extension: e },
          ...off(kind),
        })
      }
      for (const u of under) {
        out.push({
          id: `new:${u.id}`,
          column: 'files',
          label: u.name,
          icon: { kind: u.icon },
          ext: u.extensions.length === 1 ? `.${u.extensions[0]}` : undefined,
          parent: id,
          multiplayer: multiplayer(u),
          names: u.searchWords.filter((w) => !u.extensions.includes(w.toLowerCase())),
          extensions: u.extensions,
          searchOnly: u.productSearchWords,
          make: { kindId: u.id },
          ...off(u),
        })
      }
    })
  }
  return out
}

/** The rows shown now: a type's row only while its kind is unfolded. */
export function visibleEntries(entries: readonly PlusEntry[], unfolded: string | null): PlusEntry[] {
  return entries.filter((e) => !e.parent || e.parent === unfolded)
}

/** A row the keyboard and a click can pick. */
export function isPickable(entry: PlusEntry): boolean {
  return entry.enabled !== false
}

/** The row marked when the panel opens: the default agent, else the first
 *  pickable row. */
export function initialMark(columns: readonly PlusColumn[]): string | null {
  for (const c of columns) {
    const d = c.entries.find((e) => e.isDefault && isPickable(e))
    if (d) return d.id
  }
  for (const c of columns) {
    const first = c.entries.find(isPickable)
    if (first) return first.id
  }
  return null
}

// ── Typing to find ──────────────────────────────────────────────────

/** Case, spaces, dots and hyphens don't count: "Power Point", "power-point"
 *  and ".powerpoint" are the same words. */
export function normalize(text: string): string {
  return text.toLowerCase().replace(/[\s.\-_]+/g, '')
}

export interface PlusMatch {
  entry: PlusEntry
  /** The other name or extension that matched (shown at the right), or null
   *  when the name itself matched. */
  via: string | null
}

/** Does `entry` match `query`? Its name first, then its other names and
 *  extensions (an extension shows with its dot). */
export function matchEntry(entry: PlusEntry, query: string): PlusMatch | null {
  const q = normalize(query)
  if (!q) return { entry, via: null }
  if (normalize(entry.label).includes(q)) return { entry, via: null }
  for (const name of entry.names ?? []) {
    if (normalize(name).includes(q)) return { entry, via: name }
  }
  for (const ext of entry.extensions ?? []) {
    if (normalize(ext).includes(q)) return { entry, via: `.${ext}` }
  }
  // Found, but the word that found it is never shown.
  for (const word of entry.searchOnly ?? []) {
    if (normalize(word).includes(q)) return { entry, via: null }
  }
  return null
}

/** Everything that matches, as one flat list: names that start with the
 *  words first, then other matches, each in column order. A kind that
 *  unfolds isn't listed itself: its types are, each found directly. */
export function searchPlus(columns: readonly PlusColumn[], query: string): PlusMatch[] {
  const q = normalize(query)
  const all: PlusMatch[] = []
  for (const c of columns) {
    for (const e of c.entries) {
      if (e.unfolds) continue
      const m = matchEntry(e, query)
      if (m) all.push(m)
    }
  }
  const starts = (m: PlusMatch): boolean => m.via === null && normalize(m.entry.label).startsWith(q)
  return [...all.filter(starts), ...all.filter((m) => !starts(m))]
}

// ── Keyboard ────────────────────────────────────────────────────────

/** Where an arrow key moves the mark. Columns: ↑/↓ inside a column, ←/→ to
 *  the row at the same height in the next column that has one. A flat list
 *  (while typing): ↑/↓ only. Greyed rows are skipped. */
export function moveMark(
  layout: ReadonlyArray<readonly PlusEntry[]>,
  marked: string | null,
  key: 'ArrowUp' | 'ArrowDown' | 'ArrowLeft' | 'ArrowRight',
): string | null {
  const cols = layout.map((c) => c.filter(isPickable)).filter((c) => c.length > 0)
  if (cols.length === 0) return null
  let ci = cols.findIndex((c) => c.some((e) => e.id === marked))
  if (ci < 0) return cols[0][0].id
  const col = cols[ci]
  const ri = col.findIndex((e) => e.id === marked)
  if (key === 'ArrowDown') return col[Math.min(col.length - 1, ri + 1)].id
  if (key === 'ArrowUp') return col[Math.max(0, ri - 1)].id
  const step = key === 'ArrowRight' ? 1 : -1
  ci += step
  if (ci < 0 || ci >= cols.length) return marked
  const next = cols[ci]
  return next[Math.min(next.length - 1, ri)].id
}

// ── Room ────────────────────────────────────────────────────────────

/** One column's width, in CSS px. */
export const PLUS_COLUMN_PX = 220
/** The panel's padding and the lines between columns, in CSS px. */
export const PLUS_PANEL_CHROME_PX = 32

/** Do `columns` fit side by side in a window `viewportWidth` CSS px wide
 *  (less the margin kept on each side)? Below that the panel is one
 *  scrolling column with the headings. */
export function columnsFit(viewportWidth: number, columns: number, margin = 8): boolean {
  return viewportWidth - 2 * margin >= columns * PLUS_COLUMN_PX + PLUS_PANEL_CHROME_PX
}
