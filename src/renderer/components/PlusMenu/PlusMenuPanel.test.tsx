// @vitest-environment jsdom
// The + panel from the tab bar: keys (arrows inside and between columns,
// typing to find and Enter, Esc clears then closes, focus back to the +),
// what it says to a screen reader, and one column in a narrow window.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

// Mac chord glyphs in the rows.
vi.hoisted(() => {
  Object.defineProperty(window.navigator, 'platform', { value: 'MacIntel', configurable: true })
})

import { act, cleanup, fireEvent, screen } from '@testing-library/react'
import { LOCAL_HOME_HOST } from '@/lib/host-key'
import { __resetServerScopesForTests, noteServerVersion } from '@/kessel/server-scope'
import { TabBar } from '@/components/TabBar/TabBar'
import { usePresetsStore, type AgentPreset } from '@/stores/presets'
import { useSettingsStore } from '@/stores/settings'
import { useTabsStore } from '@/stores/tabs'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { closePlusMenu } from './plus-menu-open'
import { AGENT_MAKERS } from './plus-menu-model'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async () => () => {}),
}))
vi.mock('@/lib/daemon-cli', async () => {
  const actual = await vi.importActual<typeof import('@/lib/daemon-cli')>('@/lib/daemon-cli')
  return {
    ...actual,
    daemonCliGet: vi.fn(async () => new Promise(() => {})),
    daemonCliPost: vi.fn(async () => ({})),
  }
})

if (typeof Element !== 'undefined' && typeof Element.prototype.scrollIntoView !== 'function') {
  Element.prototype.scrollIntoView = () => {}
}

const realLaunch = usePresetsStore.getState().launchPreset
const realFetch = usePresetsStore.getState().fetchPresets
const realAddTabToGroup = useTabsStore.getState().addTabToGroup

function preset(id: string, label: string, command = id): AgentPreset {
  return { id, label, command, icon: null, enabled: 1, sortOrder: 0, isBuiltIn: 1, createdAt: 1 }
}

function setWidth(width: number): void {
  Object.defineProperty(window, 'innerWidth', { value: width, configurable: true })
}

async function open(): Promise<HTMLButtonElement> {
  const add = document.querySelector('[data-tab-add]') as HTMLButtonElement
  await act(async () => {
    fireEvent.click(add)
  })
  return add
}

const panel = (): HTMLElement | null => document.querySelector('[data-plus-menu]')
const field = (): HTMLInputElement => panel()!.querySelector('input') as HTMLInputElement
const marked = (): string | null => panel()!.querySelector('[data-highlighted]')?.getAttribute('data-plus-item') ?? null
const key = async (k: string, init: Record<string, unknown> = {}): Promise<void> => {
  await act(async () => {
    fireEvent.keyDown(document.activeElement ?? field(), { key: k, ...init })
  })
}
const type = async (text: string): Promise<void> => {
  await act(async () => {
    fireEvent.change(field(), { target: { value: text } })
  })
}

let launch: ReturnType<typeof vi.fn>
let addTabToGroup: ReturnType<typeof vi.fn>

beforeEach(() => {
  noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1'])
  setWidth(1280)
  launch = vi.fn(async () => {})
  addTabToGroup = vi.fn()
  useTabsStore.setState({ tabs: [], activeTabId: null, splitCount: 1, extraGroups: [], activeGroupIndex: 0, addTabToGroup })
  useSettingsStore.setState({ defaultAgent: 'codex' })
  usePresetsStore.setState({
    presets: [preset('claude', 'Claude'), preset('codex', 'Codex'), preset('gemini', 'Gemini')],
    presetsLoaded: true,
    launchPreset: launch,
    fetchPresets: vi.fn(async () => {}),
  })
  useTabsStore.getState().addTab('/ws', { title: 'T' })
  renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
})

afterEach(() => {
  act(() => closePlusMenu())
  cleanup()
  __resetServerScopesForTests()
  setWidth(1024)
  useTabsStore.setState({ tabs: [], activeTabId: null, addTabToGroup: realAddTabToGroup })
  usePresetsStore.setState({ presets: [], launchPreset: realLaunch, fetchPresets: realFetch })
})

describe('the + panel: keys', () => {
  it('guard: focus starts in the search with the default agent marked; arrows move inside and between columns', async () => {
    await open()
    expect(document.activeElement).toBe(field())
    expect(marked()).toBe('preset:codex')
    await key('ArrowDown')
    expect(marked()).toBe('preset:gemini')
    await key('ArrowUp')
    await key('ArrowUp')
    expect(marked()).toBe('preset:claude')
    await key('ArrowRight')
    expect(marked()).toBe('terminal')
    await key('ArrowDown')
    expect(marked()).toBe('new-file')
    await key('ArrowLeft')
    expect(marked()).toBe('preset:codex')
    // The field points at the marked row for a screen reader.
    expect(field().getAttribute('aria-activedescendant')).toBe(panel()!.querySelector('[data-highlighted]')!.id)
  })

  it('guard: Enter opens the default agent at once', async () => {
    await open()
    await key('Enter')
    expect(launch).toHaveBeenCalledWith(useTabsStore, 'codex', '/ws', 'tab', 0)
    expect(panel()).toBeNull()
  })

  it('guard: typing turns the columns into one list, first match marked, and Enter opens it', async () => {
    await open()
    await type('bash')
    expect(panel()!.querySelector('[data-plus-column]')).toBeNull()
    const rows = Array.from(panel()!.querySelectorAll('[data-plus-results] [data-plus-item]'))
    expect(rows.map((r) => r.getAttribute('data-plus-item'))).toEqual(['terminal'])
    expect(rows[0].querySelector('[data-plus-via]')?.textContent).toBe('bash')
    expect(marked()).toBe('terminal')
    await key('Enter')
    expect(addTabToGroup).toHaveBeenCalledWith(0, '/ws')
  })

  it('guard: a word that only finds (an agent maker) is never shown', async () => {
    const commands = Object.keys(AGENT_MAKERS)
    usePresetsStore.setState({ presets: commands.map((c) => preset(c, `Agent ${c}`, c)) })
    await open()
    for (const word of new Set(Object.values(AGENT_MAKERS))) {
      await type(word)
      // Every agent by that maker is found (two can share one), the first marked.
      const makes = commands.filter((c) => AGENT_MAKERS[c] === word).map((c) => `preset:${c}`)
      const found = Array.from(panel()!.querySelectorAll('[data-plus-results] [data-plus-item]')).map((el) => el.getAttribute('data-plus-item'))
      expect(found).toEqual(makes)
      expect(marked()).toBe(makes[0])
      const shown = [panel()!.textContent ?? '', ...Array.from(panel()!.querySelectorAll('[aria-label],[title]')).flatMap((el) => [el.getAttribute('aria-label') ?? '', el.getAttribute('title') ?? ''])].join(' ')
      expect(shown.toLowerCase().replace(/\s+/g, '')).not.toContain(word.toLowerCase())
    }
  })

  it('nothing found: one line that says so and how to go back', async () => {
    await open()
    await type('zzzz')
    expect(panel()!.querySelector('[data-plus-none]')?.textContent).toBe('Nothing matches “zzzz”. Esc clears the search.')
  })

  it('guard: Esc clears the words first, then closes and gives focus back to the +', async () => {
    const add = await open()
    await type('code')
    await key('Escape')
    expect(panel()).not.toBeNull()
    expect(field().value).toBe('')
    expect(marked()).toBe('preset:codex')
    await key('Escape')
    expect(panel()).toBeNull()
    expect(document.activeElement).toBe(add)
    expect(launch).not.toHaveBeenCalled()
    expect(addTabToGroup).not.toHaveBeenCalled()
  })

  it('a second click on the + closes it', async () => {
    await open()
    await open()
    expect(panel()).toBeNull()
  })
})

describe('the + panel: keys in one column, and picks', () => {
  it('guard: in one column ↓ goes on into the next group, and ←/→ move nothing', async () => {
    setWidth(400)
    await open()
    expect(panel()!.getAttribute('data-plus-layout')).toBe('one')
    expect(marked()).toBe('preset:codex')
    await key('ArrowRight')
    expect(marked()).toBe('preset:codex')
    await key('ArrowDown')
    expect(marked()).toBe('preset:gemini')
    await key('ArrowDown')
    expect(marked()).toBe('terminal')
    await key('ArrowLeft')
    expect(marked()).toBe('terminal')
    await key('ArrowUp')
    expect(marked()).toBe('preset:gemini')
  })

  it('guard: a double click acts once', async () => {
    await open()
    const row = panel()!.querySelector('[data-plus-item="preset:claude"]')!
    await act(async () => {
      fireEvent.click(row)
      fireEvent.click(row)
    })
    expect(launch).toHaveBeenCalledTimes(1)
  })

  it('guard: the room moving to another workspace while open closes it', async () => {
    await open()
    expect(panel()).not.toBeNull()
    await act(async () => {
      useTabsStore.setState({ activeProjectId: 'p-other', activeWorkspaceId: 'w-other' } as never)
    })
    expect(panel()).toBeNull()
  })

  it('its name is the +’s own words, and chords read as key names', async () => {
    await open()
    expect(panel()!.getAttribute('aria-label')).toBe('New tab')
    expect(panel()!.querySelector('[data-plus-item="terminal"]')!.getAttribute('aria-keyshortcuts')).toBe('Meta+T')
    expect(panel()!.querySelector('[data-plus-item="preset:codex"]')!.getAttribute('aria-keyshortcuts')).toBe('Shift+Meta+T')
  })
})

describe('the + panel: words for a screen reader', () => {
  it('a named dialog with a named group per column and rows that say what they open', async () => {
    const add = await open()
    expect(add.getAttribute('aria-expanded')).toBe('true')
    expect(add.getAttribute('aria-haspopup')).toBe('dialog')
    const dialog = screen.getByRole('dialog', { name: 'New tab' })
    expect(dialog).toBe(panel())
    expect(screen.getByRole('group', { name: 'Agents' })).toBeTruthy()
    expect(screen.getByRole('group', { name: 'Apps' })).toBeTruthy()
    expect(screen.getByRole('button', { name: /^Terminal/ }).getAttribute('aria-keyshortcuts')).toBe('Meta+T')
    expect(screen.getByRole('searchbox', { name: 'Type to find' })).toBe(field())
  })
})

describe('the + panel: room', () => {
  it('guard: side by side in a wide window; one scrolling column with the headings in a narrow one', async () => {
    await open()
    expect(panel()!.getAttribute('data-plus-layout')).toBe('columns')
    act(() => closePlusMenu())
    setWidth(400)
    await open()
    expect(panel()!.getAttribute('data-plus-layout')).toBe('one')
    expect(Array.from(panel()!.querySelectorAll('[data-plus-heading]')).map((h) => h.textContent)).toEqual(['Agents', 'Apps'])
    const body = panel()!.querySelector('[data-plus-body]') as HTMLElement
    expect(body.className).toContain('overflow-y-auto')
    expect(body.className).toContain('flex-col')
    // Never wider than the window less its margins.
    expect(panel()!.style.maxWidth).toBe('384px')
  })
})
