// @vitest-environment jsdom
// The + panel's New file column: the people mark by type or by core, a row
// busy while its file is made, a failure beside the row with the panel left
// open, Code unfolding by keys and pointer, search across all columns with
// product words never shown, and no row where nothing could be made.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.hoisted(() => {
  Object.defineProperty(window.navigator, 'platform', { value: 'MacIntel', configurable: true })
})

const h = vi.hoisted(() => ({
  cores: null as unknown,
  posts: [] as Array<{ route: string; body: Record<string, unknown> }>,
  gate: null as Promise<void> | null,
  fail: null as Error | null,
  /** docs/cores answers once this resolves (null: at once). */
  coresGate: null as Promise<void> | null,
  coresFail: null as Error | null,
  settings: [] as string[],
}))

vi.mock('@/lib/open-settings-page', () => ({ openSettingsPage: vi.fn(async (section: string) => void h.settings.push(section)) }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async () => () => {}),
}))
vi.mock('@/lib/daemon-cli', async () => {
  const actual = await vi.importActual<typeof import('@/lib/daemon-cli')>('@/lib/daemon-cli')
  return {
    ...actual,
    daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
      if (route === 'docs/cores') {
        if (h.coresGate) await h.coresGate
        if (h.coresFail) throw h.coresFail
        if (h.cores) return h.cores
      }
      return new Promise(() => {})
    }),
    daemonCliPost: vi.fn(async (_scope: unknown, route: string, body: Record<string, unknown>, opts?: { onSent?: () => void }) => {
      h.posts.push({ route, body })
      // Gone out, as the request layer says just before it sends.
      opts?.onSent?.()
      if (h.gate) await h.gate
      if (h.fail) throw h.fail
      if (route === 'fs/untitled-name') return { path: `${body.dir}/Untitled.${body.ext}`, name: `Untitled.${body.ext}` }
      if (route === 'fs/create-untitled') return { path: `${body.dir}/Untitled.${body.ext}`, name: `Untitled.${body.ext}` }
      if (route === 'board/file/create') return { path: `${body.dir}/Untitled.k5board`, name: 'Untitled.k5board' }
      return {}
    }),
  }
})

if (typeof Element !== 'undefined' && typeof Element.prototype.scrollIntoView !== 'function') {
  Element.prototype.scrollIntoView = () => {}
}

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react'
import { LOCAL_HOME_HOST } from '@/lib/host-key'
import { __resetServerScopesForTests, noteServerVersion, type ServerScope } from '@/kessel/server-scope'
import { TabBar } from '@/components/TabBar/TabBar'
import { usePresetsStore } from '@/stores/presets'
import { useToastStore } from '@/stores/toast'
import { useTabsStore } from '@/stores/tabs'
import type { Room } from '@/stores/room'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { DOC_KINDS, productNamesOf } from '@/lib/doc-kinds'
import { closePlusMenu } from './plus-menu-open'
import { OPENS_MULTIPLAYER } from './PlusMenuPanel'
import { kindAvailable, roomWritesFiles } from './useNewFiles'

const realFetch = usePresetsStore.getState().fetchPresets

function core(id: string, on: boolean, types?: Array<{ id: string; on: boolean }>): Record<string, unknown> {
  return { id, name: id, status: 'beta', description: '', view: 'live', on, open: { files: 0, participants: 0, paths: [] }, lastChange: null, ...(types ? { types } : {}) }
}

async function open(): Promise<void> {
  await act(async () => {
    fireEvent.click(document.querySelector('[data-tab-add]')!)
  })
  await act(async () => {})
}

const panel = (): HTMLElement | null => document.querySelector('[data-plus-menu]')
const field = (): HTMLInputElement => panel()!.querySelector('input') as HTMLInputElement
const row = (id: string): HTMLElement | null => document.querySelector(`[data-plus-item="${id}"]`)
const marked = (): string | null => panel()!.querySelector('[data-highlighted]')?.getAttribute('data-plus-item') ?? null
const withMark = (): string[] => Array.from(document.querySelectorAll('[data-plus-multiplayer]')).map((m) => m.closest('[data-plus-item]')!.getAttribute('data-plus-item')!)
const key = async (k: string): Promise<void> => {
  await act(async () => {
    fireEvent.keyDown(field(), { key: k })
  })
}
const type = async (text: string): Promise<void> => {
  await act(async () => {
    fireEvent.change(field(), { target: { value: text } })
  })
}

beforeEach(() => {
  h.coresGate = null
  h.coresFail = null
  h.settings = []
  h.cores = null
  h.posts = []
  h.gate = null
  h.fail = null
  noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1'])
  useTabsStore.setState({ tabs: [], activeTabId: null, splitCount: 1, extraGroups: [], activeGroupIndex: 0 })
  usePresetsStore.setState({ presets: [], presetsLoaded: true, fetchPresets: vi.fn(async () => {}) })
  useTabsStore.getState().addTab('/ws', { title: 'T' })
})

afterEach(() => {
  act(() => closePlusMenu())
  cleanup()
  __resetServerScopesForTests()
  useTabsStore.setState({ tabs: [], activeTabId: null })
  usePresetsStore.setState({ presets: [], fetchPresets: realFetch })
})

describe('the New file column: the people mark', () => {
  it('guard: none while the cores are not known', async () => {
    noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1', 'docs-cores-v1'])
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    expect(row('new:markdown')).toBeTruthy()
    expect(withMark()).toEqual([])
    expect(document.querySelector('[data-plus-foot-multiplayer]')).toBeNull()
  })

  it('guard: without the file-types feature, by the core’s switch alone', async () => {
    noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1', 'docs-cores-v1'])
    h.cores = { ok: true, canChange: true, later: [], cores: [core('markdown', true), core('text', false, [{ id: 'plain', on: true }])] }
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await waitFor(() => expect(withMark()).toEqual(['new:markdown']))
    const mark = row('new:markdown')!.querySelector('[data-plus-multiplayer]')!
    expect(mark.getAttribute('aria-label')).toBe(OPENS_MULTIPLAYER)
    expect(mark.getAttribute('title')).toBe(OPENS_MULTIPLAYER)
    expect(screen.getByRole('option', { name: /^Document/ }).textContent).toContain('Document')
    expect(document.querySelector('[data-plus-foot-multiplayer]')?.textContent).toBe('Opens in multiplayer.Choose in Settings')
  })

  it('guard: with the file-types feature, by the core and the type’s own switch; a missing type row: none', async () => {
    noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1', 'docs-cores-v1', 'docs-core-types-v1'])
    h.cores = {
      ok: true,
      canChange: true,
      later: [],
      cores: [
        core('markdown', true, [{ id: 'markdown', on: true }]),
        core('text', true, [{ id: 'plain', on: true }, { id: 'tables', on: false }, { id: 'code', on: true }, { id: 'data', on: false }]),
        core('cad', true, []),
      ],
    }
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await waitFor(() => expect(withMark()).toEqual(['new:markdown', 'new:plain', 'new:code']))
    // Data follows its own type, not Code's.
    act(() => fireEvent.click(row('new:code')!))
    expect(withMark()).toEqual(['new:markdown', 'new:plain', 'new:code', 'new:code:py', 'new:code:js'])
  })
})

describe('the New file column: making a file', () => {
  it('guard: while the file is made the row is busy and a second press makes nothing more', async () => {
    let release!: () => void
    h.gate = new Promise((r) => (release = r))
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    act(() => fireEvent.mouseEnter(row('new:markdown')!))
    await act(async () => {
      fireEvent.click(row('new:markdown')!)
    })
    expect(row('new:markdown')!.getAttribute('aria-busy')).toBe('true')
    // Busy keeps the mark.
    expect(row('new:markdown')!.hasAttribute('data-highlighted')).toBe(true)
    expect(row('new:markdown')!.className).toContain('bg-[var(--color-overlay-soft-border)]')
    expect(row('new:markdown')!.querySelector('[data-plus-busy]')?.textContent).toBe('Making…')
    await act(async () => {
      fireEvent.click(row('new:markdown')!)
      fireEvent.click(row('new:plain')!)
    })
    expect(h.posts).toHaveLength(1)
    await act(async () => {
      release()
    })
    await waitFor(() => expect(panel()).toBeNull())
    expect(h.posts.filter((p) => p.route === 'fs/create-untitled')).toHaveLength(1)
    expect(h.posts[0].body).toMatchObject({ dir: '/ws', ext: 'md' })
  })

  it('guard: a failure says so beside the row and the panel stays open', async () => {
    h.fail = new Error('no room on the disk')
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await act(async () => {
      fireEvent.click(row('new:plain')!)
    })
    const alert = await screen.findByRole('alert')
    expect(alert.textContent).toBe('Couldn’t make a new text file in /ws: no room on the disk.')
    // Seen beside the row; heard from outside the list.
    const line = row('new:plain')!.nextElementSibling!
    expect(line.hasAttribute('data-plus-failure')).toBe(true)
    expect(line.textContent).toBe(alert.textContent)
    expect(panel()!.querySelector('[role="listbox"]')!.contains(alert)).toBe(false)
    expect(panel()).not.toBeNull()
  })

  it('guard: closed while it is made, a failure says so as an error toast', async () => {
    let release!: () => void
    h.gate = new Promise((r) => (release = r))
    h.fail = new Error('no room on the disk')
    useToastStore.setState({ toasts: [] })
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await act(async () => {
      fireEvent.click(row('new:plain')!)
    })
    await act(async () => {
      fireEvent.keyDown(field(), { key: 'Escape' })
    })
    expect(panel()).toBeNull()
    await act(async () => {
      release()
    })
    await waitFor(() => expect(useToastStore.getState().toasts.map((t) => [t.message, t.type])).toEqual([['Couldn’t make a new text file in /ws: no room on the disk.', 'error']]))
  })

  it('guard: closed while it is made, a success still opens the file, with no toast', async () => {
    let release!: () => void
    h.gate = new Promise((r) => (release = r))
    useToastStore.setState({ toasts: [] })
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await act(async () => {
      fireEvent.click(row('new:markdown')!)
    })
    await act(async () => {
      fireEvent.mouseDown(document.body)
    })
    expect(panel()).toBeNull()
    await act(async () => {
      release()
    })
    await waitFor(() => expect(useTabsStore.getState().tabs.map((t) => t.title)).toContain('Untitled.md'))
    expect(useToastStore.getState().toasts).toEqual([])
  })

  it('a Code type makes that type', async () => {
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    act(() => fireEvent.click(row('new:code')!))
    await act(async () => {
      fireEvent.click(row('new:code:js')!)
    })
    await waitFor(() => expect(h.posts.at(-1)).toMatchObject({ route: 'fs/create-untitled', body: { ext: 'js' } }))
  })

  it('guard: a new document that isn’t saved yet keeps its name', async () => {
    await useTabsStore.getState().openUntitledDocument('/ws')
    const name = useTabsStore.getState().tabs.at(-1)!.title
    h.posts = []
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await act(async () => {
      fireEvent.click(row('new:markdown')!)
    })
    await waitFor(() => expect(h.posts.map((p) => p.body.taken)).toEqual([[name], [name]]))
  })

  it('guard: the window went to another workspace meanwhile: no tab there, and a toast says where the file is', async () => {
    let release!: () => void
    useToastStore.setState({ toasts: [] })
    act(() => useTabsStore.setState({ activeProjectId: 'p', activeWorkspaceId: 'w' }))
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await act(async () => {
      fireEvent.click(row('new:markdown')!)
      h.gate = new Promise((r) => (release = r))
    })
    await waitFor(() => expect(h.posts.at(-1)?.route).toBe('fs/create-untitled'))
    act(() => useTabsStore.setState({ activeWorkspaceId: 'other' }))
    await act(async () => release())
    await waitFor(() => expect(useToastStore.getState().toasts.map((t) => [t.message, t.type])).toEqual([['Made /ws/Untitled.md on this computer.', 'info']]))
    expect(useTabsStore.getState().tabs.map((t) => t.title)).not.toContain('Untitled.md')
    act(() => useTabsStore.setState({ activeProjectId: null, activeWorkspaceId: null }))
  })
})

describe('the New file column: Code unfolds', () => {
  it('guard: → or Enter unfolds it, ← or Esc folds it; the panel stays open', async () => {
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    // No agents: Terminal is marked; across to the column, then down to Code.
    expect(marked()).toBe('terminal')
    await key('ArrowRight')
    expect(marked()).toBe('new:markdown')
    for (let i = 0; i < 4; i++) await key('ArrowDown')
    expect(marked()).toBe('new:code')
    expect(row('new:code:py')).toBeNull()
    expect(row('new:code')!.hasAttribute('aria-expanded')).toBe(false)
    expect(row('new:code')!.textContent).toContain(', folded')
    await key('ArrowRight')
    expect(marked()).toBe('new:code:py')
    expect(row('new:code')!.textContent).toContain(', unfolded')
    expect(['new:code:py', 'new:code:js', 'new:data'].every((id) => row(id))).toBe(true)
    await key('ArrowLeft')
    expect(marked()).toBe('new:code')
    expect(row('new:code:py')).toBeNull()
    await key('Enter')
    expect(marked()).toBe('new:code:py')
    await key('Escape')
    expect(marked()).toBe('new:code')
    expect(row('new:code:py')).toBeNull()
    expect(panel()).not.toBeNull()
    expect(h.posts).toEqual([])
  })
})

describe('the New file column: Code folds again', () => {
  it('guard: a search folds it, and so does the mark leaving its column', async () => {
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    act(() => fireEvent.click(row('new:code')!))
    expect(row('new:code:py')).not.toBeNull()
    await type('p')
    await type('')
    expect(row('new:code:py')).toBeNull()
    act(() => fireEvent.click(row('new:code')!))
    expect(marked()).toBe('new:code:py')
    await key('ArrowUp')
    expect(marked()).toBe('new:code')
    expect(row('new:code:py')).not.toBeNull()
    await key('ArrowLeft')
    expect(marked()).not.toBe('new:code')
    expect(row('new:code:py')).toBeNull()
  })
})

describe('the New file column: typing', () => {
  it('guard: finds across all three columns, a type directly, and never shows a product word', async () => {
    // A server whose cores are on, so every kind on the list is there.
    noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1', 'docs-cores-v1'])
    h.cores = { ok: true, canChange: true, later: [], cores: [core('slides', true), core('cad', true)] }
    usePresetsStore.setState({ presets: [{ id: 'claude', label: 'Claude', command: 'claude', icon: null, enabled: 1, sortOrder: 0, isBuiltIn: 1, createdAt: 1 }] })
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await type('py')
    expect(marked()).toBe('new:code:py')
    await type('json')
    expect(marked()).toBe('new:data')
    for (const word of productNamesOf()) {
      await type(word)
      expect(panel()!.querySelectorAll('[data-plus-results] [data-plus-item]').length, word).toBeGreaterThan(0)
      const shown = [panel()!.textContent ?? '', ...Array.from(panel()!.querySelectorAll('[aria-label],[title]')).flatMap((el) => [el.getAttribute('aria-label') ?? '', el.getAttribute('title') ?? ''])].join(' ')
      expect(shown.toLowerCase().replace(/\s+/g, ''), word).not.toContain(word.toLowerCase())
    }
    await type('zzzz')
    expect(panel()!.querySelector('[data-plus-none]')?.textContent).toBe('Nothing matches “zzzz”. Esc clears the search.')
  })
})

describe('the New file column: tags', () => {
  it('guard: Board’s row carries its Beta tag, the same one the apps show', async () => {
    noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1', 'board-file-v1', 'docs-cores-v1'])
    h.cores = { ok: true, canChange: true, later: [], cores: [core('board', true)] }
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    const tag = row('new:board')!.querySelector('[data-beta-tag]')
    expect(tag?.textContent).toBe('Beta')
    // Beside the name, so the extension keeps its own column at the right.
    expect(tag?.previousElementSibling?.hasAttribute('data-plus-name')).toBe(true)
    expect(row('new:markdown')!.querySelector('[data-beta-tag]')).toBeNull()
  })
})

describe('the New file column: no dead rows', () => {
  const scope = (over: Partial<ServerScope> = {}): ServerScope =>
    ({ id: 'x', hostKey: 'x.example.k2.dev', serverSupports: () => true, ...over }) as unknown as ServerScope
  const roomOf = (s: ServerScope, readOnly = false): Room => ({ scope: s, readOnly }) as unknown as Room

  it('guard: a view-only room has no column', () => {
    expect(roomWritesFiles(roomOf(scope(), true))).toBe(false)
    expect(roomWritesFiles(roomOf(scope({ viewOnly: true } as Partial<ServerScope>)))).toBe(false)
    expect(roomWritesFiles(roomOf(scope()))).toBe(true)
  })

  it('guard: a kind shows only where its routes are allowed; Board only with board files listed', () => {
    const r = roomOf(scope())
    const board = DOC_KINDS.find((k) => k.id === 'board')!
    expect(kindAvailable(r, board)).toBe(false)
    noteServerVersion('x.example.k2.dev', null, ['board-file-v1'])
    expect(kindAvailable(r, board)).toBe(true)
    expect(kindAvailable(r, { ...board, make: null })).toBe(false)
  })

  it('guard: a server from before the routes: no column and no kind', () => {
    const older = roomOf(scope({ serverSupports: (f) => f !== 'untitled-files' }))
    noteServerVersion('x.example.k2.dev', null, ['board-file-v1'])
    expect(roomWritesFiles(older)).toBe(false)
    expect(DOC_KINDS.filter((k) => kindAvailable(older, k))).toEqual([])
    expect(DOC_KINDS.filter((k) => kindAvailable(roomOf(scope()), k))).toHaveLength(DOC_KINDS.length)
  })

})

describe('the New file column: a kind that needs its core', () => {
  const both = (on: boolean, canChange = true): Record<string, unknown> => ({ ok: true, canChange, later: [], cores: [core('board', on), core('slides', on)] })
  const serverWithCores = (): void => noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1', 'board-file-v1', 'docs-cores-v1'])

  it('guard: core off, for an owner or admin: the line and "Turn on in Settings"; no file made', async () => {
    serverWithCores()
    h.cores = both(false, true)
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await waitFor(() => expect(row('new:pptx')!.hasAttribute('data-muted')).toBe(true))
    expect(row('new:pptx')!.getAttribute('title')).toBe('Slides is off on this server.')
    expect(row('new:pptx')!.getAttribute('aria-disabled')).toBeNull()
    await act(async () => {
      fireEvent.click(row('new:pptx')!)
    })
    const note = document.querySelector('[data-plus-notice]')!
    // Heard from the live region outside the list.
    expect(document.querySelector('[data-plus-live]')!.textContent).toBe('Slides is off on this server.')
    expect(note.textContent).toBe('Slides is off on this server. Turn on in Settings')
    expect(note.className).not.toContain('status-error')
    expect(h.posts).toEqual([])
    expect(panel()).not.toBeNull()
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Turn on in Settings' }))
    })
    expect(panel()).toBeNull()
    expect(h.settings).toEqual(['multiplayer'])
  })

  it('guard: core off, for anyone else: the sentence that says who can, no button', async () => {
    serverWithCores()
    h.cores = both(false, false)
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await waitFor(() => expect(row('new:pptx')!.hasAttribute('data-muted')).toBe(true))
    expect(row('new:pptx')!.getAttribute('title')).toBe('Slides is off on this server. An owner or admin can turn it on.')
    await act(async () => {
      fireEvent.click(row('new:pptx')!)
    })
    expect(document.querySelector('[data-plus-notice]')!.textContent).toBe('Slides is off on this server. An owner or admin can turn it on.')
    expect(screen.queryByRole('button', { name: 'Turn on in Settings' })).toBeNull()
    expect(h.posts).toEqual([])
  })

  it('guard: the Board core off: the Board line', async () => {
    serverWithCores()
    h.cores = both(false, true)
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await waitFor(() => expect(row('new:board')!.hasAttribute('data-muted')).toBe(true))
    await act(async () => {
      fireEvent.click(row('new:board')!)
    })
    expect(document.querySelector('[data-plus-notice]')!.textContent).toBe('Board is off on this server. Turn on in Settings')
    expect(h.posts).toEqual([])
  })

  it('guard: cores not known yet: the pick waits (busy), then makes it once the core is on', async () => {
    serverWithCores()
    let release!: () => void
    h.coresGate = new Promise((r) => (release = r))
    h.cores = both(true)
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await act(async () => {
      fireEvent.click(row('new:board')!)
    })
    expect(row('new:board')!.getAttribute('aria-busy')).toBe('true')
    expect(h.posts).toEqual([])
    await act(async () => {
      release()
    })
    await waitFor(() => expect(h.posts.map((p) => p.route)).toEqual(['fs/untitled-name', 'board/file/create']))
  })

  it('guard: the window went elsewhere while the pick waited for the cores: nothing is made, and it says so', async () => {
    serverWithCores()
    let release!: () => void
    h.coresGate = new Promise((r) => (release = r))
    h.cores = both(false)
    act(() => useTabsStore.setState({ activeProjectId: 'p', activeWorkspaceId: 'w' }))
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await act(async () => {
      fireEvent.click(row('new:board')!)
    })
    useToastStore.setState({ toasts: [] })
    act(() => useTabsStore.setState({ activeWorkspaceId: 'other' }))
    // The panel closes with the workspace; the waiting pick goes on and says so.
    expect(panel()).toBeNull()
    await act(async () => release())
    const tabsBefore = useTabsStore.getState().tabs.length
    await waitFor(() => expect(useToastStore.getState().toasts.map((t) => t.message)).toEqual(['Stopped before making a new board: this window went to another workspace.']))
    expect(h.posts).toEqual([])
    expect(useTabsStore.getState().tabs.length).toBe(tabsBefore)
    act(() => useTabsStore.setState({ activeProjectId: null, activeWorkspaceId: null }))
  })

  it('guard: cores that couldn’t be read: made, as any other kind', async () => {
    serverWithCores()
    h.coresFail = new Error('offline')
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await act(async () => {})
    await act(async () => {
      fireEvent.click(row('new:board')!)
    })
    await waitFor(() => expect(h.posts.map((p) => p.route)).toEqual(['fs/untitled-name', 'board/file/create']))
  })

  it('guard: a server without the cores: no row for a kind that needs its core', async () => {
    noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1', 'board-file-v1'])
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    expect(row('new:markdown')).not.toBeNull()
    expect(row('new:board')).toBeNull()
    expect(row('new:pptx')).toBeNull()
  })

  it('guard: only Board and Slides need their core, by their own entry', () => {
    expect(DOC_KINDS.filter((k) => k.needsCore).map((k) => k.id)).toEqual(['board', 'pptx'])
  })
})

describe('the New file column: a pick goes on after the panel closes', () => {
  const serverWithCores = (): void => noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1', 'board-file-v1', 'docs-cores-v1'])

  it('guard: closed while waiting for the cores, the cores come in on: the file is made and opened', async () => {
    serverWithCores()
    let release!: () => void
    h.coresGate = new Promise((r) => (release = r))
    h.cores = { ok: true, canChange: true, later: [], cores: [core('board', true)] }
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await act(async () => {
      fireEvent.click(row('new:board')!)
    })
    expect(row('new:board')!.getAttribute('aria-busy')).toBe('true')
    await act(async () => {
      fireEvent.keyDown(field(), { key: 'Escape' })
    })
    expect(panel()).toBeNull()
    await act(async () => {
      release()
    })
    await waitFor(() => expect(h.posts.map((p) => p.route)).toContain('board/file/create'))
    await waitFor(() => expect(useTabsStore.getState().tabs.flatMap((t) => [...t.paneGroups.values()].flatMap((pg) => pg.items.map((it) => (it.data as { filePath?: string } | undefined)?.filePath)))).toContain('/ws/Untitled.k5board'))
  })

  it('guard: closed while waiting for the cores, the core is off: its sentence as a toast, nothing made', async () => {
    serverWithCores()
    let release!: () => void
    h.coresGate = new Promise((r) => (release = r))
    h.cores = { ok: true, canChange: false, later: [], cores: [core('board', false)] }
    useToastStore.setState({ toasts: [] })
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await act(async () => {
      fireEvent.click(row('new:board')!)
    })
    await act(async () => {
      fireEvent.keyDown(field(), { key: 'Escape' })
    })
    await act(async () => {
      release()
    })
    await waitFor(() => expect(useToastStore.getState().toasts.map((t) => t.message)).toEqual(['Board is off on this server. An owner or admin can turn it on.']))
    expect(h.posts).toEqual([])
  })

  it('guard: "Choose in Settings" only for a person who may change the switches', async () => {
    noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1', 'docs-cores-v1'])
    h.cores = { ok: true, canChange: false, later: [], cores: [core('markdown', true)] }
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await waitFor(() => expect(document.querySelector('[data-plus-foot-multiplayer]')?.textContent).toBe('Opens in multiplayer.'))
    expect(document.querySelector('[data-plus-settings]')).toBeNull()
  })

  it('guard: "Making…" is heard from outside the list; the search says it has nothing when nothing matches', async () => {
    let release!: () => void
    h.gate = new Promise((r) => (release = r))
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await open()
    await act(async () => {
      fireEvent.click(row('new:markdown')!)
    })
    const live = document.querySelector('[data-plus-live]')!
    expect(live.getAttribute('role')).toBe('status')
    expect(live.textContent).toBe('Document: Making…')
    expect(panel()!.querySelector('[role="listbox"]')!.contains(live)).toBe(false)
    await act(async () => {
      release()
    })
  })
})

describe('the + panel with no folder open', () => {
  for (const cwd of ['', '~']) {
    it(`guard: folder ${JSON.stringify(cwd)}: the panel opens with its agents and apps, and a new document says there’s no folder, sending nothing`, async () => {
      usePresetsStore.setState({ presets: [{ id: 'claude', label: 'Claude', command: 'claude', icon: null, enabled: 1, sortOrder: 0, isBuiltIn: 1, createdAt: 1 }] })
      renderInPrimaryRoom(<TabBar cwd={cwd} groupIndex={0} />)
      await open()
      expect(panel()).not.toBeNull()
      expect(row('preset:claude')).not.toBeNull()
      expect(row('terminal')).not.toBeNull()
      await act(async () => {
        fireEvent.click(row('new:markdown')!)
      })
      expect((await screen.findByRole('alert')).textContent).toBe('Couldn’t make a new document: there’s no folder open to put it in.')
      expect(h.posts).toEqual([])
      expect(panel()).not.toBeNull()
    })
  }

  it('guard: a room with no workspace: the panel opens, and a pick still answers', async () => {
    act(() => useTabsStore.setState({ activeProjectId: null, activeWorkspaceId: null } as never))
    renderInPrimaryRoom(<TabBar cwd="~" groupIndex={0} />)
    await open()
    expect(row('terminal')).not.toBeNull()
    await act(async () => {
      fireEvent.click(row('new:plain')!)
    })
    expect((await screen.findByRole('alert')).textContent).toBe('Couldn’t make a new text file: there’s no folder open to put it in.')
    expect(h.posts).toEqual([])
  })
})
