// What the + panel lists, and how typing finds it. Pure: the panel draws
// these entries, the openers (the tab bar's +, the Desktop dock's +) give the
// facts (presets, gates, the Changes state), and the pick goes to
// runPlusPick by the entry's id.
//
// Columns: Agents (the enabled presets in the person's order, the default
// marked with ⇧⌘T) and Apps (Terminal, File, Browser, Design, Board where the
// server has it, Mobile, Desktop, Changes, then the dock's drawer apps).
// Typing turns every column into one flat list of what matches.

import type { ReactNode } from 'react'
import type { AgentPreset } from '@/stores/presets'
import type { ChangesMenuState } from '@/stores/git-changes'

export type PlusColumnId = 'agents' | 'apps'

/** The built-in glyphs the panel knows how to draw. */
export type PlusGlyph = 'terminal' | 'file' | 'browser' | 'design' | 'board' | 'mobile' | 'desktop' | 'changes'

export type PlusIcon = { glyph: PlusGlyph } | { preset: { label: string; emoji: string | null } } | { node: ReactNode }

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
}

export interface PlusColumn {
  id: PlusColumnId
  title: string
  entries: PlusEntry[]
}

export interface PlusMenuInput {
  presets: readonly AgentPreset[]
  defaultPresetId: string | null
  /** Option is held where a sandbox is possible: presets say so and lose ⇧⌘T. */
  sandboxHint: boolean
  changes: ChangesMenuState
  mobile: boolean
  board: boolean
  desktop: boolean
  /** The chord labels, each only where that chord works from here; null hides it. */
  chords: { terminal: string | null; newFile: string | null; defaultAgent: string | null; mobile: string | null }
  /** More apps at the end of the Apps column (the dock's drawer apps). */
  extraApps?: ReadonlyArray<{ id: string; label: string; icon?: ReactNode }>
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
    { id: 'new-file', column: 'apps', label: 'File', icon: { glyph: 'file' }, shortcut: input.chords.newFile ?? undefined, names: ['new file', 'untitled'] },
    { id: 'browser', column: 'apps', label: 'Browser', icon: { glyph: 'browser' }, names: ['web', 'website', 'internet'] },
    { id: 'design', column: 'apps', label: 'Design', icon: { glyph: 'design' } },
  ]
  // A new board file in this folder, where the server has the feature.
  if (input.board) apps.push({ id: 'board', column: 'apps', label: 'Board', badge: 'Beta', icon: { glyph: 'board' }, extensions: ['k5board'], names: ['whiteboard', 'canvas', 'drawing board'] })
  if (input.mobile) apps.push({ id: 'mobile', column: 'apps', label: 'Mobile', icon: { glyph: 'mobile' }, shortcut: input.chords.mobile ?? undefined, names: ['phone', 'simulator'] })
  // This server machine's screen, where the server has the routes.
  if (input.desktop) apps.push({ id: 'desktop', column: 'apps', label: 'Desktop', badge: 'Beta', icon: { glyph: 'desktop' }, names: ['remote desktop', 'screen'] })
  apps.push(changesEntry(input.changes))
  ;(input.extraApps ?? []).forEach((app, i) => {
    apps.push({ id: app.id, column: 'apps', label: app.label, icon: app.icon === undefined ? undefined : { node: app.icon }, groupStart: i === 0 })
  })
  return [
    { id: 'agents', title: 'Agents', entries: agents },
    { id: 'apps', title: 'Apps', entries: apps },
  ]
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
 *  words first, then other matches, each in column order. */
export function searchPlus(columns: readonly PlusColumn[], query: string): PlusMatch[] {
  const q = normalize(query)
  const all: PlusMatch[] = []
  for (const c of columns) {
    for (const e of c.entries) {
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
