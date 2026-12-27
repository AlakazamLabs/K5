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
import { fadeListEdges, frameLift, restingSize } from './PlusMenuPanel'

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
    expect(marked()).toBe('browser')
    await key('ArrowLeft')
    expect(marked()).toBe('preset:codex')
    // The field points at the marked row for a screen reader.
    expect(field().getAttribute('aria-activedescendant')).toBe(panel()!.querySelector('[data-highlighted]')!.id)
  })

  it('guard: Enter opens the default agent at once', async () => {
    await open()
    await key('Enter')
    expect(launch).toHaveBeenCalledWith(useTabsStore, 'codex', '/ws', 'tab', 0, expect.objectContaining({ cwd: '/ws', group: 0 }))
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
    expect(screen.getByRole('option', { name: /^Terminal/ }).getAttribute('aria-keyshortcuts')).toBe('Meta+T')
    expect(screen.getByRole('combobox', { name: 'Type to find' })).toBe(field())
  })

  it('guard: one listbox the search field controls, a group per column, options with the marked one selected', async () => {
    await open()
    const box = screen.getByRole('combobox', { name: 'Type to find' })
    expect(box.getAttribute('aria-expanded')).toBe('true')
    expect(box.getAttribute('aria-autocomplete')).toBe('list')
    const list = screen.getByRole('listbox', { name: 'New tab' })
    expect(box.getAttribute('aria-controls')).toBe(list.id)
    for (const name of ['Agents', 'Apps', 'New file']) {
      const group = screen.getByRole('group', { name })
      expect(list.contains(group), name).toBe(true)
      expect(group.querySelectorAll('[role="option"]').length, name).toBeGreaterThan(0)
    }
    const selected = list.querySelectorAll('[role="option"][aria-selected="true"]')
    expect(selected).toHaveLength(1)
    expect(selected[0].id).toBe(box.getAttribute('aria-activedescendant'))
    expect(selected[0].getAttribute('data-plus-item')).toBe('preset:codex')
    await key('ArrowDown')
    expect(list.querySelector('[aria-selected="true"]')?.getAttribute('data-plus-item')).toBe('preset:gemini')
    // Code keeps its open or folded state.
    // Code says it is folded in its name (an option has no expanded state).
    expect(screen.getByRole('option', { name: 'Code, folded' }).hasAttribute('aria-expanded')).toBe(false)
    // Nothing matches: the field says the list is closed.
    await type('zzzz')
    expect(box.getAttribute('aria-expanded')).toBe('false')
    // A search folds Code; so does the mark leaving its column.
    await type('')
  })
})

describe('the + panel: look', () => {
  it('guard: the search field is quiet (no focus ring), the panel’s other controls keep theirs', async () => {
    await open()
    expect(field().className).not.toMatch(/\bk2-focus\b/)
    expect(field().hasAttribute('data-k2-search-quiet')).toBe(true)
    await type('x')
    expect(panel()!.querySelector('[data-k2-search-clear]')!.hasAttribute('data-k2-focus')).toBe(true)
  })

  it('guard: column headings are semibold, group headings are not', async () => {
    await open()
    const headings = Array.from(panel()!.querySelectorAll('[data-plus-heading]'))
    expect(headings.map((h) => h.textContent)).toEqual(['Agents', 'Apps', 'New file'])
    for (const h of headings) expect(h.className).toContain('font-semibold')
    for (const g of Array.from(panel()!.querySelectorAll('[data-plus-subheading]'))) expect(g.className).not.toContain('font-semibold')
  })

  it('guard: a type stands at the normal edge in results, indented only under its unfolded kind', async () => {
    await open()
    await type('py')
    expect(panel()!.querySelector('[data-plus-item="new:code:py"]')!.className).toMatch(/\bpl-3\b/)
    await type('')
    act(() => fireEvent.click(panel()!.querySelector('[data-plus-item="new:code"]')!))
    expect(panel()!.querySelector('[data-plus-item="new:code:py"]')!.className).toMatch(/\bpl-8\b/)
  })

  it('guard: the ⌥ line only while an agent row is shown', async () => {
    noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1', 'sandbox-microvm-v1'])
    await open()
    const line = (): string => panel()!.querySelector('[data-plus-foot-sandbox]')?.textContent ?? ''
    expect(line()).toBe('Hold ⌥ to open an agent in a sandbox')
    await type('json')
    expect(line()).toBe('')
    await type('clau')
    expect(line()).toBe('Hold ⌥ to open an agent in a sandbox')
  })
})

describe('the + panel: room', () => {
  it('guard: at rest nothing is held; typing holds the resting size as a floor (it may grow, never shrink); a zoom change reads it again', async () => {
    let width = 640
    const real = Element.prototype.getBoundingClientRect
    const spy = vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
      if (this.hasAttribute('data-plus-menu')) return { x: 0, y: 0, left: 0, top: 0, right: width, bottom: 300, width, height: 300, toJSON: () => ({}) } as DOMRect
      return real.call(this)
    })
    try {
      await open()
      // At rest the panel follows what's in it: no fixed width, no floor.
      expect(panel()!.style.width).toBe('')
      expect(panel()!.style.minWidth).toBe('')
      expect(panel()!.hasAttribute('data-plus-held')).toBe(false)
      width = 200
      await type('py')
      // Typing: the resting size (640) is the floor; the width itself stays free, so wider content still fits.
      expect(panel()!.hasAttribute('data-plus-held')).toBe(true)
      expect(panel()!.style.minWidth).toBe('640px')
      expect(panel()!.style.width).toBe('')
      await type('')
      expect(panel()!.style.minWidth).toBe('')
      // The zoom changes (it lives in <html>'s style): the resting size is read again.
      width = 512
      await act(async () => {
        document.documentElement.style.setProperty('--k2-app-zoom', '1.25')
        await new Promise((r) => setTimeout(r, 0))
      })
      await type('p')
      expect(panel()!.style.minWidth).toBe('512px')
      // A zoom change while typing keeps the held size: the narrow list on screen is never measured.
      width = 200
      await act(async () => {
        document.documentElement.style.removeProperty('--k2-app-zoom')
        await new Promise((r) => setTimeout(r, 0))
      })
      expect(panel()!.style.minWidth).toBe('512px')
    } finally {
      spy.mockRestore()
    }
  })

  it('guard: the marked row carries one words colour, the primary one, never secondary as well', async () => {
    await open()
    const marked = panel()!.querySelector('[data-highlighted]') as HTMLElement
    expect(marked).not.toBeNull()
    expect(marked.className).toContain('text-[var(--color-text-primary)]')
    expect(marked.className).not.toContain('text-[var(--color-text-secondary)]')
    const other = panel()!.querySelector('[data-plus-item]:not([data-highlighted])') as HTMLElement
    expect(other.className).not.toContain('text-[var(--color-text-primary)]')
  })

  it('guard: opened upwards from the dock, the gap counts from the dock frame\'s top, not the button\'s', () => {
    const nav = document.createElement('nav')
    nav.setAttribute('data-desktop-dock', '')
    const plus = document.createElement('button')
    nav.appendChild(plus)
    document.body.appendChild(nav)
    const box = (top: number, height: number) => ({ x: 0, y: top, left: 0, top, right: 40, bottom: top + height, width: 40, height, toJSON: () => ({}) }) as DOMRect
    vi.spyOn(nav, 'getBoundingClientRect').mockReturnValue(box(842, 52))
    vi.spyOn(plus, 'getBoundingClientRect').mockReturnValue(box(848, 40))
    try {
      expect(frameLift(plus)).toBe(6)
      const loose = document.createElement('button')
      document.body.appendChild(loose)
      expect(frameLift(loose)).toBe(0)
      loose.remove()
    } finally {
      nav.remove()
    }
  })

  it('guard: the list fades only at an edge with more beyond it, and not at all when it fits', () => {
    const list = document.createElement('div')
    const at = (scrollTop: number, clientHeight: number, scrollHeight: number): string | null => {
      Object.defineProperty(list, 'clientHeight', { configurable: true, value: clientHeight })
      Object.defineProperty(list, 'scrollHeight', { configurable: true, value: scrollHeight })
      Object.defineProperty(list, 'scrollTop', { configurable: true, value: scrollTop })
      fadeListEdges(list)
      return list.getAttribute('data-plus-fade')
    }
    expect(at(0, 300, 300)).toBe('')
    expect(at(0, 300, 900)).toBe('bottom')
    expect(at(300, 300, 900)).toBe('top bottom')
    expect(at(600, 300, 900)).toBe('top')
    expect(at(0, 300, 300)).toBe('')
  })

  it('guard: the resting size is read without the open animation\'s scale', async () => {
    const el = document.createElement('div')
    document.body.appendChild(el)
    el.style.scale = '0.96'
    const spy = vi.spyOn(el, 'getBoundingClientRect').mockReturnValue({ x: 0, y: 0, left: 0, top: 0, right: 635.52, bottom: 384, width: 635.52, height: 384, toJSON: () => ({}) } as DOMRect)
    try {
      const size = restingSize(el)
      expect(Math.round(size.width)).toBe(662)
      expect(Math.round(size.height)).toBe(400)
    } finally {
      spy.mockRestore()
      el.remove()
    }
  })

  it('guard: side by side in a wide window; one scrolling column with the headings in a narrow one', async () => {
    await open()
    expect(panel()!.getAttribute('data-plus-layout')).toBe('columns')
    act(() => closePlusMenu())
    setWidth(400)
    await open()
    expect(panel()!.getAttribute('data-plus-layout')).toBe('one')
    expect(Array.from(panel()!.querySelectorAll('[data-plus-heading]')).map((h) => h.textContent)).toEqual(['Agents', 'Apps', 'New file'])
    const body = panel()!.querySelector('[data-plus-body]') as HTMLElement
    expect(body.className).toContain('overflow-y-auto')
    expect(body.className).toContain('flex-col')
    // Never wider than the window less its margins.
    expect(panel()!.style.maxWidth).toBe('384px')
  })
})

describe('what the panel reads of its room and press', () => {
  it('guard: the whole room and press only go on to what makes files, opens tabs and asks git; the panel reads them as PanelRoom and PanelPress', async () => {
    const { readFileSync } = await import('node:fs')
    const { resolve } = await import('node:path')
    const src = readFileSync(resolve(__dirname, 'PlusMenuPanel.tsx'), 'utf8')
    const uses = src.match(/\b(passOn|pressOn)\b[^\n]*/g) ?? []
    const allowed = [
      /^passOn,$/,
      /^pressOn,$/,
      /^pressOn$/,
      /^passOn\.scope, target\.cwd\)/,
      /^passOn, target\.cwd\]\)/,
      /^passOn, pressOn, close\)$/,
      /^passOn, id, target,/,
      /^passOn, press, target, gates\.canSandbox\]/,
    ]
    const stray = uses.filter((u) => !allowed.some((re) => re.test(u)))
    expect(stray).toEqual([])
    expect(src).toContain('const press: PanelPress = pressOn')
  })
})

describe('the keyboard’s mark', () => {
  const keyed = (): string | null => panel()!.querySelector('[data-plus-keyed]')?.getAttribute('data-plus-item') ?? null

  it('guard: arrows or a letter typed: the marked row draws its own edge; the pointer takes it away; no ring on the field', async () => {
    await open()
    expect(keyed()).toBeNull()
    await key('ArrowDown')
    expect(keyed()).toBe(marked())
    const row = panel()!.querySelector('[data-plus-keyed]')!
    expect(row.getAttribute('data-k2-chamfer')).toBe('control')
    expect(row.className).toContain('[box-shadow:inset_0_0_0_1px_var(--color-control-edge)]')
    expect(row.className).toContain('text-[var(--color-text-primary)]')
    const other = Array.from(panel()!.querySelectorAll<HTMLElement>('[data-plus-item]')).find((el) => el !== row && !el.hasAttribute('aria-disabled'))!
    act(() => void fireEvent.mouseEnter(other))
    expect(marked()).toBe(other.getAttribute('data-plus-item'))
    expect(keyed()).toBeNull()
    await type('term')
    expect(keyed()).toBe(marked())
    expect(field().hasAttribute('data-k2-chamfer') ? field().getAttribute('data-k2-search-quiet') : '').toBe('')
  })
})
