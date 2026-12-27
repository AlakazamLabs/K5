// The + panel's model: the columns, typing to find (case, spaces, dots and
// hyphens don't count; the other name that matched is shown), the keys, and
// when the columns fit side by side.

import { describe, expect, it } from 'vitest'
import type { AgentPreset } from '@/stores/presets'
import { DOC_KINDS, type DocKind } from '@/lib/doc-kinds'
import { buildPlusColumns, newFileEntries, visibleEntries, columnsFit, initialMark, moveMark, normalize, searchPlus, type PlusMenuInput } from './plus-menu-model'

function preset(id: string, label: string, command: string, enabled = 1): AgentPreset {
  return { id, label, command, icon: null, enabled, sortOrder: 0, isBuiltIn: 1, createdAt: 1 }
}

function input(over: Partial<PlusMenuInput> = {}): PlusMenuInput {
  return {
    presets: [preset('claude', 'Claude Code', 'claude'), preset('codex', 'Codex', 'codex'), preset('off', 'Off', 'off', 0)],
    defaultPresetId: 'codex',
    sandboxHint: false,
    changes: 'changes',
    mobile: true,
    desktop: false,
    chords: { terminal: '⌘T', newFile: '⌘N', defaultAgent: '⇧⌘T', mobile: '⇧⌘M' },
    ...over,
  }
}

describe('the columns', () => {
  it('Agents: enabled presets in order, ⇧⌘T on the default only; Apps as today', () => {
    const [agents, apps] = buildPlusColumns(input())
    expect(agents.entries.map((e) => e.label)).toEqual(['Claude Code', 'Codex'])
    expect(agents.entries.map((e) => e.shortcut)).toEqual([undefined, '⇧⌘T'])
    expect(apps.entries.map((e) => e.id)).toEqual(['terminal', 'browser', 'design', 'mobile', 'changes'])
    expect(initialMark([agents, apps])).toBe('preset:codex')
  })

  it('a chord that does not work from here shows no label', () => {
    const [agents, apps] = buildPlusColumns(input({ chords: { terminal: null, newFile: null, defaultAgent: null, mobile: null } }))
    expect(agents.entries.every((e) => e.shortcut === undefined)).toBe(true)
    expect(apps.entries.every((e) => e.shortcut === undefined)).toBe(true)
  })

  it('guard: extra apps (the dock’s side panels) come last in Apps, under their own small heading', () => {
    const [, apps] = buildPlusColumns(input({ extraApps: [{ id: 'app:files', label: 'Files' }, { id: 'app:agent', label: 'Agent' }] }))
    expect(apps.entries.slice(-2).map((e) => [e.id, e.subgroup])).toEqual([
      ['app:files', 'Side panels'],
      ['app:agent', undefined],
    ])
  })
})

describe('typing to find', () => {
  it('guard: case, spaces, dots and hyphens do not count', () => {
    expect(normalize('Power Point')).toBe(normalize('powerpoint'))
    expect(normalize('power-point')).toBe(normalize('PowerPoint'))
    expect(normalize('.Power.Point')).toBe('powerpoint')
  })

  it('guard: finds what people call it, and says which name matched', () => {
    const cols = buildPlusColumns(input())
    const first = (q: string): [string, string | null] => {
      const m = searchPlus(cols, q)[0]
      return [m.entry.id, m.via]
    }
    expect(first('Z SH')).toEqual(['terminal', 'zsh'])
    expect(first('console')).toEqual(['terminal', 'console'])
    expect(first('web-site')).toEqual(['browser', 'website'])
    expect(first('Inter.net')).toEqual(['browser', 'internet'])
    // Agents by name, command and maker.
    expect(first('claudecode')).toEqual(['preset:claude', null])
    expect(first('Claude')).toEqual(['preset:claude', null])
    // A maker finds its agent, but its name is never shown.
    expect(first('anthropic')).toEqual(['preset:claude', null])
    expect(first('open ai')).toEqual(['preset:codex', null])
  })

  it('one flat list across the columns; names that start with the words come first', () => {
    const cols = buildPlusColumns(input())
    const ids = searchPlus(cols, 'de').map((m) => m.entry.id)
    // Design starts with the words; Claude Code and Codex only contain them.
    expect(ids[0]).toBe('design')
    expect(ids).toEqual(['design', 'preset:claude', 'preset:codex'])
    const withFiles = buildPlusColumns(input({ newFiles: { kinds: DOC_KINDS, multiplayer: () => false } }))
    expect(searchPlus(withFiles, 'k5board').map((m) => [m.entry.id, m.via])).toEqual([['new:board', '.k5board']])
    expect(searchPlus(cols, 'nothing like this')).toEqual([])
  })
})

describe('the keys', () => {
  const cols = buildPlusColumns(input())
  const layout = cols.map((c) => c.entries)

  it('↑/↓ inside a column, ←/→ to the same height in the next', () => {
    expect(moveMark(layout, 'preset:claude', 'ArrowDown')).toBe('preset:codex')
    expect(moveMark(layout, 'preset:codex', 'ArrowDown')).toBe('preset:codex')
    expect(moveMark(layout, 'preset:codex', 'ArrowRight')).toBe('browser')
    expect(moveMark(layout, 'browser', 'ArrowLeft')).toBe('preset:codex')
    expect(moveMark(layout, 'mobile', 'ArrowLeft')).toBe('preset:codex')
  })

  it('greyed rows are skipped', () => {
    const greyed = buildPlusColumns(input({ changes: 'clean' })).map((c) => c.entries)
    expect(moveMark(greyed, 'mobile', 'ArrowDown')).toBe('mobile')
  })
})

describe('room', () => {
  it('guard: two columns fit at 800×600 and 150 % zoom (about 533 CSS px wide); three do not, so the panel is one column there', () => {
    expect(columnsFit(533, 2)).toBe(true)
    expect(columnsFit(533, 3)).toBe(false)
    expect(columnsFit(400, 2)).toBe(false)
  })
})

describe('the New file column', () => {
  const none = (): boolean => false
  const rows = (kinds: readonly DocKind[]): Array<[string, string | undefined, string | undefined]> =>
    newFileEntries(kinds, none).map((e) => [e.id, e.subgroup, e.ext])

  it('Write, Draw, Present in order; the extension only where a kind has one; Code unfolds into its types and Data', () => {
    expect(rows(DOC_KINDS)).toEqual([
      ['new:markdown', 'Write', '.md'],
      ['new:plain', undefined, '.txt'],
      ['new:tables', undefined, '.csv'],
      ['new:web', undefined, '.html'],
      ['new:code', undefined, undefined],
      ['new:code:py', undefined, '.py'],
      ['new:code:js', undefined, '.js'],
      ['new:data', undefined, '.json'],
      ['new:board', 'Draw', '.k5board'],
      ['new:dxf', undefined, '.dxf'],
      ['new:pptx', 'Present', '.pptx'],
    ])
    const entries = newFileEntries(DOC_KINDS, none)
    expect(entries.find((e) => e.id === 'new:code')?.unfolds).toBe(true)
    expect(entries.filter((e) => e.parent === 'new:code').map((e) => e.label)).toEqual(['Python', 'JavaScript', 'Data'])
    expect(entries.find((e) => e.id === 'new:code:js')?.make).toEqual({ kindId: 'code', extension: 'js' })
    // Folded: the types aren't shown.
    expect(visibleEntries(entries, null).map((e) => e.id)).not.toContain('new:code:py')
    expect(visibleEntries(entries, 'new:code').map((e) => e.id)).toContain('new:code:py')
  })

  it('guard: an empty group is not there; without Slides (one entry less) there is no Present', () => {
    const withoutSlides = DOC_KINDS.filter((k) => k.id !== 'pptx')
    expect(newFileEntries(withoutSlides, none).map((e) => e.subgroup).filter(Boolean)).toEqual(['Write', 'Draw'])
    expect(newFileEntries(withoutSlides, none).map((e) => e.id)).not.toContain('new:pptx')
    expect(newFileEntries(DOC_KINDS.filter((k) => k.group !== 'draw'), none).map((e) => e.subgroup).filter(Boolean)).toEqual(['Write', 'Present'])
  })

  it('the heading carries ⌘N only where it works; no kinds: no column', () => {
    const cols = buildPlusColumns(input({ newFiles: { kinds: DOC_KINDS, multiplayer: none } }))
    expect(cols.map((c) => [c.id, c.title, c.shortcut])).toEqual([
      ['agents', 'Agents', undefined],
      ['apps', 'Apps', undefined],
      ['files', 'New file', '⌘N'],
    ])
    const noChord = buildPlusColumns(input({ chords: { terminal: null, newFile: null, defaultAgent: null, mobile: null }, newFiles: { kinds: DOC_KINDS, multiplayer: none } }))
    expect(noChord.at(-1)?.shortcut).toBeUndefined()
    expect(buildPlusColumns(input({ newFiles: { kinds: [], multiplayer: none } })).map((c) => c.id)).toEqual(['agents', 'apps'])
    expect(buildPlusColumns(input({ newFiles: null })).map((c) => c.id)).toEqual(['agents', 'apps'])
  })

  it('guard: typing finds across all three columns; a type directly; product words find but are never shown', () => {
    const cols = buildPlusColumns(input({ newFiles: { kinds: DOC_KINDS, multiplayer: none } }))
    const hit = (q: string): Array<[string, string | null]> => searchPlus(cols, q).map((m) => [m.entry.id, m.via])
    expect(hit('py')).toEqual([['new:code:py', null]])
    expect(hit('.js')[0]).toEqual(['new:code:js', '.js'])
    expect(hit('json')).toEqual([['new:data', '.json']])
    expect(hit('data')[0]).toEqual(['new:data', null])
    // "code" finds each type (the folded kind itself isn't listed).
    expect(hit('code').map((h) => h[0])).toEqual(expect.arrayContaining(['new:code:py', 'new:code:js']))
    expect(hit('code').map((h) => h[0])).not.toContain('new:code')
    for (const word of ['autocad', 'power point']) {
      const found = searchPlus(cols, word)
      expect(found.length, word).toBeGreaterThan(0)
      for (const m of found) expect(`${m.entry.label}${m.via ?? ''}${m.entry.ext ?? ''}`.toLowerCase().replace(/\s/g, '')).not.toContain(word.replace(/\s/g, ''))
    }
    expect(hit('autocad')).toEqual([['new:dxf', null]])
    expect(hit('powerpoint')).toEqual([['new:pptx', null]])
  })

  it('the people mark follows each kind, Data by its own', () => {
    const marked = newFileEntries(DOC_KINDS, (k) => k.id === 'data' || k.id === 'markdown')
    expect(marked.filter((e) => e.multiplayer).map((e) => e.id)).toEqual(['new:markdown', 'new:data'])
  })
})
