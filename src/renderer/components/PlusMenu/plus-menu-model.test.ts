// The + panel's model: the columns, typing to find (case, spaces, dots and
// hyphens don't count; the other name that matched is shown), the keys, and
// when the columns fit side by side.

import { describe, expect, it } from 'vitest'
import type { AgentPreset } from '@/stores/presets'
import { buildPlusColumns, columnsFit, initialMark, moveMark, normalize, searchPlus, type PlusMenuInput } from './plus-menu-model'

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
    board: false,
    desktop: false,
    chords: { terminal: '⌘T', newFile: '⌘N', defaultAgent: '⇧⌘T', mobile: '⌘⇧M' },
    ...over,
  }
}

describe('the columns', () => {
  it('Agents: enabled presets in order, ⇧⌘T on the default only; Apps as today', () => {
    const [agents, apps] = buildPlusColumns(input())
    expect(agents.entries.map((e) => e.label)).toEqual(['Claude Code', 'Codex'])
    expect(agents.entries.map((e) => e.shortcut)).toEqual([undefined, '⇧⌘T'])
    expect(apps.entries.map((e) => e.id)).toEqual(['terminal', 'new-file', 'browser', 'design', 'mobile', 'changes'])
    expect(initialMark([agents, apps])).toBe('preset:codex')
  })

  it('a chord that does not work from here shows no label', () => {
    const [agents, apps] = buildPlusColumns(input({ chords: { terminal: null, newFile: null, defaultAgent: null, mobile: null } }))
    expect(agents.entries.every((e) => e.shortcut === undefined)).toBe(true)
    expect(apps.entries.every((e) => e.shortcut === undefined)).toBe(true)
  })

  it('extra apps (the dock drawer) come last in Apps, the first with a line above', () => {
    const [, apps] = buildPlusColumns(input({ extraApps: [{ id: 'app:files', label: 'Files' }, { id: 'app:agent', label: 'Agent' }] }))
    expect(apps.entries.slice(-2).map((e) => [e.id, e.groupStart])).toEqual([
      ['app:files', true],
      ['app:agent', false],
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
    const cols = buildPlusColumns(input({ board: true }))
    const ids = searchPlus(cols, 'de').map((m) => m.entry.id)
    // Design starts with the words; Claude Code and Codex only contain them.
    expect(ids[0]).toBe('design')
    expect(ids).toEqual(['design', 'preset:claude', 'preset:codex'])
    const board = searchPlus(cols, 'k5board')
    expect(board.map((m) => [m.entry.id, m.via])).toEqual([['board', '.k5board']])
    expect(searchPlus(cols, 'nothing like this')).toEqual([])
  })
})

describe('the keys', () => {
  const cols = buildPlusColumns(input())
  const layout = cols.map((c) => c.entries)

  it('↑/↓ inside a column, ←/→ to the same height in the next', () => {
    expect(moveMark(layout, 'preset:claude', 'ArrowDown')).toBe('preset:codex')
    expect(moveMark(layout, 'preset:codex', 'ArrowDown')).toBe('preset:codex')
    expect(moveMark(layout, 'preset:codex', 'ArrowRight')).toBe('new-file')
    expect(moveMark(layout, 'new-file', 'ArrowLeft')).toBe('preset:codex')
    expect(moveMark(layout, 'mobile', 'ArrowLeft')).toBe('preset:codex')
  })

  it('greyed rows are skipped', () => {
    const greyed = buildPlusColumns(input({ changes: 'clean' })).map((c) => c.entries)
    expect(moveMark(greyed, 'mobile', 'ArrowDown')).toBe('mobile')
  })
})

describe('room', () => {
  it('guard: two columns fit at 800×600 and 150 % zoom (about 533 CSS px wide); three do not', () => {
    expect(columnsFit(533, 2)).toBe(true)
    expect(columnsFit(533, 3)).toBe(false)
    expect(columnsFit(400, 2)).toBe(false)
  })
})
