import { describe, expect, it } from 'vitest'
import { checkedModelRow, composeModelId, defaultModelHarness, friendlyModelLabel, modelFamilyLabel, modelPickerRows, modelSuggestionsForAgent } from './model-choices'

describe('model choices (0.46.13)', () => {
  it('lists only this harness’s models', () => {
    expect(modelSuggestionsForAgent('/usr/local/bin/claude --dangerously-skip-permissions')).toEqual(['opus', 'sonnet', 'haiku'])
    expect(modelSuggestionsForAgent('codex --yolo')).toContain('gpt-5.3-codex')
    expect(modelSuggestionsForAgent('bash')).toEqual([])
    const rows = modelPickerRows({ harness: 'claude', mode: 'thread', serverDefault: 'opus' })
    expect(rows.map((r) => r.value)).toEqual(['', 'opus', 'sonnet', 'haiku'])
    expect(rows.some((r) => r.value.startsWith('gpt'))).toBe(false)
  })

  it('the Thread’s first row names what the server default is now', () => {
    const [first] = modelPickerRows({ harness: 'claude', mode: 'thread', serverDefault: 'opus' })
    expect(first).toEqual({ value: '', label: 'Server default (Opus 5.5)', secondary: 'Set in Settings → Providers / Models' })
    expect(modelPickerRows({ harness: 'claude', mode: 'thread', serverDefault: null })[0].label).toBe('Server default (harness picks)')
  })

  it('Settings has no server-default row: unset reads Harness default', () => {
    const rows = modelPickerRows({ harness: 'claude', mode: 'setting' })
    expect(rows[0].label).toBe('Harness default')
    expect(rows.some((r) => r.label.startsWith('Server default'))).toBe(false)
  })

  it('filters by name and id, and keeps a current model that isn’t a suggestion', () => {
    expect(modelPickerRows({ harness: 'claude', mode: 'thread', query: 'op' }).map((r) => r.value)).toEqual(['opus'])
    expect(modelPickerRows({ harness: 'claude', mode: 'thread', query: 'HAIKU 5' }).map((r) => r.value)).toEqual(['haiku'])
    expect(modelPickerRows({ harness: 'claude', mode: 'thread', query: 'xyz' })).toEqual([])
    expect(modelPickerRows({ harness: 'claude', mode: 'thread', current: 'claude-opus-5-5' }).map((r) => r.value)).toContain('claude-opus-5-5')
  })

  it('checks the current model, else the default row', () => {
    const rows = modelPickerRows({ harness: 'claude', mode: 'thread', serverDefault: 'opus', current: 'haiku' })
    expect(checkedModelRow(rows, 'haiku', 'opus')).toBe('haiku')
    expect(checkedModelRow(rows, 'opus', 'opus')).toBe('')
    expect(checkedModelRow(rows, null, 'opus')).toBe('')
  })

  it('the composer names the model the chat is on, the server default included', () => {
    expect(composeModelId({ harness: 'claude', current: 'haiku', serverDefault: 'opus' })).toBe('haiku')
    expect(composeModelId({ harness: 'claude', current: 'opus', serverDefault: 'opus' })).toBe('opus')
    expect(composeModelId({ harness: 'claude', current: null, serverDefault: 'opus' })).toBe('opus')
    expect(composeModelId({ harness: 'claude', current: '  ', serverDefault: null })).toBeNull()
  })

  it('the composer names no model for a shell', () => {
    expect(composeModelId({ harness: 'zsh', current: null, serverDefault: 'opus' })).toBeNull()
  })

  it('the family is the first word of the name', () => {
    expect(modelFamilyLabel('opus')).toBe('Opus')
    expect(modelFamilyLabel('haiku')).toBe('Haiku')
    expect(modelFamilyLabel('gpt-5.3-codex')).toBe('gpt-5.3-codex')
  })

  it('maps CLI names to the settings keys', () => {
    expect(defaultModelHarness('claude')).toBe('claude')
    expect(defaultModelHarness('agent')).toBe('cursor-agent')
    expect(defaultModelHarness('aider')).toBeNull()
  })
})

describe('friendlyModelLabel', () => {
  it('guard: the picker\'s short ids keep their names', () => {
    expect(friendlyModelLabel('opus')).toBe('Opus 5.5')
    expect(friendlyModelLabel('sonnet')).toBe('Sonnet 5.5')
    expect(friendlyModelLabel('haiku')).toBe('Haiku 5.5')
  })

  it('guard: a full Claude id reads as family and version, never the raw id', () => {
    expect(friendlyModelLabel('claude-opus-5-5')).toBe('Opus 5.5')
    expect(friendlyModelLabel('claude-sonnet-4-5-20250929')).toBe('Sonnet 4.5')
    expect(friendlyModelLabel('claude-opus-4-20250514')).toBe('Opus 4')
    expect(friendlyModelLabel('claude-opus-4-1-20250805')).toBe('Opus 4.1')
    expect(friendlyModelLabel('claude-3-5-sonnet-20241022')).toBe('Sonnet 3.5')
    expect(friendlyModelLabel('claude-3-opus-20240229')).toBe('Opus 3')
    expect(friendlyModelLabel('claude-opus-4-6[1m]')).toBe('Opus 4.6 (1M)')
    expect(friendlyModelLabel(' Claude-Haiku-4-5 ')).toBe('Haiku 4.5')
  })

  it('guard: any other id shows as itself', () => {
    expect(friendlyModelLabel('gpt-5.3-codex')).toBe('gpt-5.3-codex')
    expect(friendlyModelLabel('grok-4')).toBe('grok-4')
    expect(friendlyModelLabel('claude-3-7-sonnet-latest')).toBe('claude-3-7-sonnet-latest')
    expect(friendlyModelLabel('composer-1')).toBe('composer-1')
  })
})
