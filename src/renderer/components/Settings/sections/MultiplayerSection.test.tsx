// @vitest-environment jsdom

// Settings → Cores → Multiplayer (Beta), prd-multiplayer-cores-settings-v1
// §1, §10.4. The rows come from the daemon's `GET /cli/docs/cores`; a click
// posts exactly `{"multiplayerCores": {"<id>": <bool>}}` to settings/update;
// turning a core off while files are open live asks first; a Member sees the
// switches disabled; the daemon's refusal shows under the row; a
// `doc_cores_changed` refetches.

import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'

type Json = Record<string, unknown>

const h = vi.hoisted(() => ({
  cores: null as unknown,
  gets: [] as string[],
  posts: [] as Array<{ route: string; body: unknown }>,
  postError: null as Error | null,
  getError: null as Error | null,
  postGate: null as Promise<void> | null,
}))

const events = vi.hoisted(() => ({ handlers: new Set<(e: unknown) => void>() }))
/** A re-read of the server's features (`rereadServerFeatures`), as the page hears it. */
const features = vi.hoisted(() => ({ nonce: 0, subs: new Set<() => void>() }))
vi.mock('@/lib/reread-features', async (orig) => {
  const { useSyncExternalStore } = await import('react')
  return {
    ...(await orig<typeof import('@/lib/reread-features')>()),
    useServerFeatures: () =>
      useSyncExternalStore(
        (fn: () => void) => (features.subs.add(fn), () => void features.subs.delete(fn)),
        () => features.nonce,
      ),
  }
})
const featuresArrive = (): void => {
  features.nonce++
  features.subs.forEach((fn) => fn())
}

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

vi.mock('@/lib/daemon-cli', async (orig) => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    ...(await orig<typeof import('@/lib/daemon-cli')>()),
    daemonCliGet: primaryOnly(async (route: string) => {
      if (route !== 'docs/cores') throw new Error(`unexpected GET ${route}`)
      h.gets.push(route)
      if (h.getError) throw h.getError
      return h.cores
    }),
    daemonCliPost: primaryOnly(async (route: string, body: unknown) => {
      h.posts.push({ route, body })
      if (h.postGate) await h.postGate
      if (h.postError) throw h.postError
      if (route !== 'settings/update') throw new Error(`unexpected POST ${route}`)
      return { multiplayerCoresReport: { changed: [], closed: 0, written: 0, failed: [] } }
    }),
  }
})

vi.mock('@/stores/session-events', async (orig) => ({
  ...(await orig<typeof import('@/stores/session-events')>()),
  onDocCoresChanged: (_scope: unknown, fn: (e: unknown) => void) => {
    events.handlers.add(fn)
    return () => void events.handlers.delete(fn)
  },
}))

import ConfirmDialog from '@/components/ConfirmDialog/ConfirmDialog'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { ONE_SWITCH_LINE } from './MultiplayerApps'
import { MultiplayerSection, MULTIPLAYER_EDITORS_ONLY_INTRO, MULTIPLAYER_INTRO, MULTIPLAYER_MANIFEST, MULTIPLAYER_MEMBER_LINE, MULTIPLAYER_OFF_FOR_ALL, saveImmediatelyNumbers, SAVE_IMMEDIATELY_OFF_LINE, SAVE_IMMEDIATELY_ON_LINE, SAVE_IMMEDIATELY_WHEN_LINE, SAVE_IMMEDIATELY_MANIFEST, SAVE_IMMEDIATELY_NAME, SAVE_IMMEDIATELY_OWNER_LINE, SAVE_IMMEDIATELY_RESTART_LINE } from './MultiplayerSection'
import { EDITOR_PREVIEW_MANIFEST } from '@/components/Editor/EditorPreviewSwitch'
import { primaryScope } from '@/kessel/server-scope'
import { useSettingsStore } from '@/stores/settings'
import { useConnectHostStore } from '@/stores/connect-host'
import { failedWriteBackLine, openNowLine, parseDocCores, plainCore, turnOffMessage, turnOffTitle } from './multiplayer-cores-api'
import { searchManifest, SECTION_LABELS } from '../searchManifest'
import { PRODUCT_NAME } from '@/lib/brand'

/** The page's own switches: the live workbook preview's (a per-computer key, its own tests) is left out. */
const coreSwitches = (): HTMLElement[] => screen.getAllByRole('switch').filter((s) => !s.closest('[data-testid="multiplayer-live-workbook"], [data-testid="editor-preview-switches"]'))

function core(id: string, name: string, over: Json = {}): Json {
  return {
    id,
    name,
    status: 'beta',
    description: `${name} description.`,
    view: id === 'any-file' ? 'none' : 'live',
    on: false,
    open: { files: 0, participants: 0, paths: [] },
    lastChange: null,
    ...over,
  }
}

function answer(over: Json = {}, markdown: Json = {}): Json {
  return {
    ok: true,
    canChange: true,
    later: ['CSV grid', 'Word'],
    cores: [
      core('markdown', 'Markdown core', markdown),
      core('text', 'Text and code core'),
      core('any-file', 'Any other file'),
    ],
    ...over,
  }
}

function sw(name: string): HTMLButtonElement {
  return screen.getByRole('switch', { name }) as HTMLButtonElement
}

function row(id: string): HTMLElement {
  const el = document.querySelector<HTMLElement>(`[data-settings-id="multiplayer.${id}"]`)
  if (!el) throw new Error(`no row multiplayer.${id}`)
  return el
}

async function mount(n = 3): Promise<void> {
  render(
    <>
      <MultiplayerSection />
      <ConfirmDialog />
    </>,
  )
  await waitFor(() => expect(coreSwitches()).toHaveLength(n))
}

async function settle(): Promise<void> {
  await act(async () => {
    await new Promise((r) => setTimeout(r, 0))
  })
}

beforeEach(() => {
  sessionStorage.clear()
  h.cores = answer()
  h.gets = []
  h.posts = []
  h.postError = null
  h.getError = null
  h.postGate = null
  events.handlers.clear()
})

afterEach(() => {
  cleanup()
})

describe('Settings → Cores → Multiplayer', () => {
  it('guard: a server without types: one switch per core, in the new groups, with our words; one we don’t know keeps the server’s', async () => {
    h.cores = answer({
      later: ['CSV grid', 'Word', 'Slides'],
      cores: [core('any-file', 'Any other file'), core('extra', 'Extra core', { status: 'stable', view: 'none' }), core('text', 'Text and code core'), core('markdown', 'Markdown core')],
    })
    await mount(4)
    expect(h.gets).toEqual(['docs/cores'])
    expect(screen.getByRole('heading', { name: /^Multiplayer ?Beta$/ })).toBeTruthy()
    expect(screen.getAllByRole('heading', { level: 3 }).map((x) => x.textContent).slice(0, 3)).toEqual(['Work together live', 'Agents work in these files', 'All other files'])
    // "The usual way" is what off means: the section says what on adds.
    expect(screen.getByTestId('multiplayer-group-other').textContent).toContain('On adds who’s here, a lock and versions beside the file.')
    expect(screen.getByTestId('multiplayer-group-other').textContent).not.toContain('They open the usual way')
    expect(coreSwitches().map((s) => s.getAttribute('aria-label'))).toEqual(['Document', 'Text or code', 'Extra core', 'All other files'])
    expect(sw('Document').getAttribute('aria-checked')).toBe('false')
    expect(within(row('document')).getByText('Notes and pages in Markdown.')).toBeTruthy()
    expect(within(row('extra')).getByText('Extra core description.')).toBeTruthy()
    const intro = document.querySelector('header')!.textContent!
    expect(intro).toContain(MULTIPLAYER_INTRO)
    expect(intro).toContain('Keep your work in git while multiplayer is new.')
    expect(intro).not.toContain('agents keep working')
    expect(intro).toContain(MULTIPLAYER_OFF_FOR_ALL)
    expect(within(row('text')).getByText(ONE_SWITCH_LINE)).toBeTruthy()
    expect(within(row('any-file')).getByText(ONE_SWITCH_LINE)).toBeTruthy()
    expect(screen.getAllByText(ONE_SWITCH_LINE)).toHaveLength(2)
    expect(screen.queryByText(MULTIPLAYER_MEMBER_LINE)).toBeNull()
    expect(document.querySelector('[aria-expanded][aria-controls]:not([data-testid="multiplayer-samples"] *)')).toBeNull()
    expect(screen.getByTestId('multiplayer-later').textContent).toBe('Coming later: CSV grid, Word, Slides.')
  })

  it('Member: switches visible but disabled, plus the line; a click writes nothing', async () => {
    h.cores = answer({ canChange: false })
    await mount()
    for (const s of coreSwitches()) expect((s as HTMLButtonElement).disabled).toBe(true)
    expect(screen.getByText("Only the server's owner or an Admin can change these.")).toBeTruthy()
    fireEvent.click(sw('Document'))
    await settle()
    expect(h.posts).toEqual([])
  })

  it('turning on: no dialog, the write body is exact, then a refetch', async () => {
    await mount()
    h.cores = answer({}, { on: true })
    fireEvent.click(sw('Document'))
    await waitFor(() => expect(sw('Document').getAttribute('aria-checked')).toBe('true'))
    expect(screen.queryByText('Turn off multiplayer for Document?')).toBeNull()
    expect(within(row('document')).getByRole('status').textContent).toBe('Document: on. These files open in multiplayer, for everyone on this server.')
    expect(h.posts).toEqual([{ route: 'settings/update', body: { multiplayerCores: { markdown: true } } }])
    expect(JSON.stringify(h.posts[0].body)).toBe('{"multiplayerCores":{"markdown":true}}')
    expect(h.gets).toEqual(['docs/cores', 'docs/cores'])
  })

  it('turning off with nothing open flips with no dialog', async () => {
    h.cores = answer({}, { on: true })
    await mount()
    h.cores = answer()
    fireEvent.click(sw('Document'))
    await waitFor(() => expect(h.posts).toHaveLength(1))
    expect(screen.queryByText('Turn off multiplayer for Document?')).toBeNull()
    expect(h.posts[0]).toEqual({ route: 'settings/update', body: { multiplayerCores: { markdown: false } } })
  })

  it('turning off with files open live asks first: Cancel writes nothing, Turn off writes {markdown:false}', async () => {
    const open = { files: 2, participants: 3, paths: ['notes.md', 'plan.md'] }
    h.cores = answer({}, { on: true, open })
    await mount()
    fireEvent.click(sw('Document'))
    await waitFor(() => expect(screen.getByText('Turn off multiplayer for Document?')).toBeTruthy())
    expect(
      screen.getByText(
        `2 files are open live (notes.md, plan.md). ${PRODUCT_NAME} writes every change to disk, closes them, and they reopen the usual way. Their history stays.`,
      ),
    ).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
    await settle()
    expect(screen.queryByText('Turn off multiplayer for Document?')).toBeNull()
    expect(h.posts).toEqual([])
    expect(sw('Document').getAttribute('aria-checked')).toBe('true')

    fireEvent.click(sw('Document'))
    await waitFor(() => expect(screen.getByText('Turn off multiplayer for Document?')).toBeTruthy())
    h.cores = answer()
    fireEvent.click(screen.getByRole('button', { name: 'Turn off' }))
    await waitFor(() => expect(sw('Document').getAttribute('aria-checked')).toBe('false'))
    expect(h.posts).toEqual([{ route: 'settings/update', body: { multiplayerCores: { markdown: false } } }])
  })

  it("says what failed under the row, with the daemon's refusal quietly under it (role=alert)", async () => {
    await mount()
    h.postError = new DaemonHttpError('updating "multiplayerCores" requires the Owner or Admin role', 403, null)
    fireEvent.click(sw('Document'))
    const alert = await within(row('document')).findByRole('alert')
    expect(alert.textContent).toBe(
      'Couldn’t turn on Document. Nothing changed.The server said: updating "multiplayerCores" requires the Owner or Admin role.',
    )
    expect(within(row('text')).queryByRole('alert')).toBeNull()
    expect(sw('Document').getAttribute('aria-checked')).toBe('false')
  })

  it('a doc_cores_changed event refetches and repaints', async () => {
    await mount()
    expect(h.gets).toEqual(['docs/cores'])
    expect(events.handlers.size).toBe(1)
    h.cores = answer({}, { on: true })
    act(() => {
      for (const fn of events.handlers) {
        fn({ kind: 'doc_cores_changed', cores: { markdown: true, text: false, 'any-file': false }, core: 'markdown', on: true, by: 'Anna' })
      }
    })
    await waitFor(() => expect(sw('Document').getAttribute('aria-checked')).toBe('true'))
    expect(h.gets).toEqual(['docs/cores', 'docs/cores'])
  })

  it('the open-now line shows only while the core is on and files are open', async () => {
    h.cores = answer({}, { on: true, open: { files: 2, participants: 3, paths: ['notes.md', 'plan.md'] } })
    await mount()
    expect(screen.getByTestId('multiplayer-open-document').textContent).toBe(
      'Open live now: 2 files (notes.md, plan.md), 3 people and agents.',
    )
    cleanup()
    // Off (the runtime still counting): no open-now line.
    h.cores = answer({}, { on: false, open: { files: 2, participants: 3, paths: ['notes.md', 'plan.md'] } })
    await mount()
    expect(screen.queryByTestId('multiplayer-open-document')).toBeNull()
    // Singular wording.
    expect(openNowLine({ files: 1, participants: 1, paths: ['notes.md'] })).toBe(
      'Open live now: 1 file (notes.md), 1 person or agent.',
    )
    expect(turnOffMessage({ files: 1, participants: 1, paths: ['notes.md'] })).toBe(
      `1 file is open live (notes.md). ${PRODUCT_NAME} writes every change to disk, closes them, and they reopen the usual way. Their history stays.`,
    )
  })

  it('a failed write-back from the last turn-off shows one line per path until the core is on again', async () => {
    const lastChange = {
      on: false,
      by: 'user:anna',
      at: 1761830000,
      closed: 2,
      written: 1,
      failed: [
        { path: 'notes.md', error: 'no space left on the disk' },
        { path: 'docs/plan.md', error: 'permission denied' },
      ],
    }
    h.cores = answer({}, { on: false, lastChange })
    await mount()
    expect(screen.getAllByTestId('multiplayer-failed-markdown').map((e) => e.textContent)).toEqual([
      `notes.md couldn't be written when multiplayer was turned off for Markdown files (no space left on the disk). Its last changes are kept in ${PRODUCT_NAME}'s history, and turning multiplayer on again for Markdown files writes them.`,
      `docs/plan.md couldn't be written when multiplayer was turned off for Markdown files (permission denied). Its last changes are kept in ${PRODUCT_NAME}'s history, and turning multiplayer on again for Markdown files writes them.`,
    ])
    cleanup()
    h.cores = answer({}, { on: true, lastChange: { ...lastChange, on: false } })
    await mount()
    expect(screen.queryByTestId('multiplayer-failed-markdown')).toBeNull()
  })

  it('a malformed answer is a plain error card with Try again, never a guess or a crash', async () => {
    expect(() => parseDocCores({ ok: true, canChange: true, cores: [{ id: 'markdown' }] })).toThrow('cores[0].name is not text')
    expect(() => parseDocCores({ ok: true, cores: [] })).toThrow("the reply's canChange is not true or false")
    expect(() => parseDocCores({})).toThrow("the server's answer was missing the list of file kinds")
    h.cores = {}
    render(<MultiplayerSection />)
    const alert = await screen.findByRole('alert')
    expect(alert.textContent).toContain('Couldn’t load the multiplayer settings')
    expect(alert.textContent).toContain("The server's answer was missing the list of file kinds.")
    expect(alert.textContent).not.toContain('docs/cores')
    h.cores = answer()
    fireEvent.click(screen.getByRole('button', { name: 'Try again' }))
    await waitFor(() => expect(coreSwitches()).toHaveLength(3))
    expect(screen.queryByRole('alert')).toBeNull()
  })

  it('a refused read says so in words, with the server’s reason quietly', async () => {
    h.getError = new DaemonHttpError('docs runtime is starting', 503, null)
    render(<MultiplayerSection />)
    const alert = await screen.findByRole('alert')
    expect(alert.textContent).toContain('Couldn’t load the multiplayer settings')
    expect(alert.textContent).toContain('The server said: docs runtime is starting.')
  })

  it('a server with no cores says so instead of an empty card', async () => {
    h.cores = answer({ cores: [] })
    render(<MultiplayerSection />)
    expect((await screen.findByTestId('multiplayer-empty')).textContent).toContain('No kinds of files to choose yet')
  })

  it('search finds "Multiplayer" by name and keywords', () => {
    expect(SECTION_LABELS.multiplayer).toBe('Multiplayer')
    expect(MULTIPLAYER_MANIFEST.map((e) => [e.id, e.section, e.label])).toEqual([['multiplayer.cores', 'multiplayer', 'Multiplayer']])
    // Search finds the any-file core by file type, and names no product.
    for (const kind of ['PSD', 'CAD', '3D', 'blend', 'DWG', 'csv', 'pptx', 'spreadsheet']) {
      expect(searchManifest(MULTIPLAYER_MANIFEST, kind).map((e) => e.id)).toEqual(['multiplayer.cores'])
    }
    expect(JSON.stringify(MULTIPLAYER_MANIFEST)).not.toMatch(/photoshop|adobe|blender|excel|powerpoint|word\b/i)
    for (const q of ['Multiplayer', 'live docs', 'live editing', 'co-editing', 'board', 'k5board']) {
      expect(searchManifest(MULTIPLAYER_MANIFEST, q).map((e) => e.id)).toEqual(['multiplayer.cores'])
    }
    // "markdown" also finds the new markdown editor's switch, which lives here too.
    expect(searchManifest([...MULTIPLAYER_MANIFEST, ...EDITOR_PREVIEW_MANIFEST], 'markdown').map((e) => e.id).sort()).toEqual(['multiplayer.cores', 'multiplayer.new-markdown-editor'])
  })
})

describe('core names in a sentence', () => {
  it('names a known core as its kind of file, and an unknown one by the daemon’s name', () => {
    expect(turnOffTitle({ id: 'markdown', name: 'Markdown core', description: '' })).toBe('Turn off multiplayer for Markdown files?')
    expect(turnOffTitle({ id: 'any-file', name: 'Any other file', description: '' })).toBe('Turn off multiplayer for any other file?')
    expect(turnOffTitle({ id: 'sheets', name: 'Sheets core', description: '' })).toBe('Turn off multiplayer for Sheets core?')
    expect(failedWriteBackLine({ id: 'text', name: 'Text and code core', description: '' }, { path: 'a.txt', error: 'no space left on the disk' })).toBe(
      "a.txt couldn't be written when multiplayer was turned off for text and code files (no space left on the disk). " +
        `Its last changes are kept in ${PRODUCT_NAME}'s history, and turning multiplayer on again for text and code files writes them.`,
    )
    // The Board's daemon text names a CLI call; Settings says it plainly.
    expect(plainCore({ id: 'board', name: 'Board', description: "Off: agents' k2 board calls are refused" })).toEqual({
      name: 'Boards',
      description: 'A whiteboard Garden for you and your agents, single-person for now. When this is off, boards are hidden and agents can’t open them. Your boards are kept.',
      sentence: 'boards',
    })
  })
})

describe('Settings → Cores → Multiplayer: while a switch saves', () => {
  it('shows Saving… beside the switch and holds it until the write lands', async () => {
    await mount()
    let release: () => void = () => {}
    h.postGate = new Promise<void>((r) => (release = r))
    fireEvent.click(sw('Document'))
    expect((await screen.findByTestId('multiplayer-saving')).textContent).toBe('Saving…')
    expect(sw('Document').disabled).toBe(true)
    h.cores = answer({}, { on: true })
    release()
    await waitFor(() => expect(screen.queryByTestId('multiplayer-saving')).toBeNull())
    expect(sw('Document').getAttribute('aria-checked')).toBe('true')
  })
})

const type = (id: string, name: string, extensions: string[], on = true, over: Json = {}): Json => ({ id, name, extensions, on, ...over })
/** A server that can turn off single kinds of file. */
const typed = (over: Record<string, Json> = {}): Json =>
  answer({
    cores: [
      core('markdown', 'Markdown core', { on: true, types: [type('markdown', 'Markdown', ['md', 'markdown'])], ...over.markdown }),
      core('text', 'Text and code core', { on: true, types: [type('plain', 'Plain text', ['txt', 'log']), type('tables', 'Tables', ['csv', 'tsv'], false), type('code', 'Code', ['js', 'ts', 'py', 'rs', 'sh'])], ...over.text }),
      core('cad', 'CAD core', { view: 'none', types: [type('dxf', '.dxf drawings', ['dxf']), type('dwg', '.dwg drawings', ['dwg'])], ...over.cad }),
      core('blend', 'BLEND core', { view: 'none', on: true, types: [type('blend', '3D scenes', ['blend'])] }),
    ],
  })
const body = (): unknown => h.posts.at(-1)?.body
const unfold = (name: string): void => void fireEvent.click(screen.getByRole('button', { name }))

describe('Settings → Multiplayer: a switch for each kind of file', () => {
  beforeEach(() => {
    h.cores = typed()
  })

  it('guard: an app with several kinds says how many are on and folds open to them; remembered in this window', async () => {
    await mount()
    // Off is off for agents too, also per kind of file.
    expect(document.querySelector('header')!.textContent).toContain(MULTIPLAYER_OFF_FOR_ALL)
    expect(document.querySelector('header')!.textContent).not.toContain('agents keep working')
    expect(coreSwitches().map((s) => [s.getAttribute('aria-label'), s.getAttribute('aria-checked')])).toEqual([['Document', 'true'], ['Text or code', 'mixed'], ['CAD and 3D', 'mixed']])
    expect(row('text').textContent).toContain('2 of 3 on.')
    expect(row('document').textContent).toContain('.md .markdown')
    expect(screen.queryByRole('button', { name: 'Document' })).toBeNull()
    const fold = screen.getByRole('button', { name: 'Text or code' })
    expect(fold.getAttribute('aria-expanded')).toBe('false')
    fireEvent.click(fold)
    expect(fold.getAttribute('aria-expanded')).toBe('true')
    const list = document.getElementById(fold.getAttribute('aria-controls')!)!
    expect(within(list).getAllByRole('switch').map((s) => [s.getAttribute('aria-label'), s.getAttribute('aria-checked')])).toEqual([['Text or code: Plain text', 'true'], ['Text or code: Tables', 'false'], ['Text or code: Code', 'true']])
    expect(list.textContent).toContain('.js .ts .py .rs…')
    cleanup()
    render(<MultiplayerSection />)
    await waitFor(() => expect(screen.getByRole('button', { name: 'Text or code' }).getAttribute('aria-expanded')).toBe('true'))
    expect(screen.getByRole('button', { name: 'CAD and 3D' }).getAttribute('aria-expanded')).toBe('false')
  })

  it('guard: one kind on or off sends the core’s whole off-list, never the core', async () => {
    await mount()
    unfold('Text or code')
    fireEvent.click(sw('Text or code: Code'))
    await waitFor(() => expect(h.posts).toHaveLength(1))
    expect(body()).toEqual({ multiplayerTypesOff: { text: ['tables', 'code'] } })
    await waitFor(() => expect(sw('Text or code: Tables').disabled).toBe(false))
    fireEvent.click(sw('Text or code: Tables'))
    await waitFor(() => expect(h.posts).toHaveLength(2))
    expect(body()).toEqual({ multiplayerTypesOff: { text: [] } })
  })

  it('guard: a kind turned off closes its open files: it asks first, about its files only; Cancel writes nothing; the core stays on', async () => {
    h.cores = typed({ markdown: { open: { files: 3, participants: 3, paths: ['a.md', 'b.md', 'c.md'] }, types: [type('markdown', 'Markdown', ['md', 'markdown'], true, { open: { files: 2, participants: 3, paths: ['a.md', 'b.md'] } })] } })
    await mount()
    fireEvent.click(sw('Document'))
    expect(await screen.findByText('Turn off multiplayer for Document?')).toBeTruthy()
    expect(screen.getByText(turnOffMessage({ files: 2, participants: 3, paths: ['a.md', 'b.md'] }))).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
    await settle()
    expect(h.posts).toEqual([])
    fireEvent.click(sw('Document'))
    fireEvent.click(await screen.findByRole('button', { name: 'Turn off' }))
    await waitFor(() => expect(h.posts).toHaveLength(1))
    expect(body()).toEqual({ multiplayerTypesOff: { markdown: ['markdown'] } })
  })

  it('guard: turning all off asks only about what closes: the kinds on now, under their own name when one is clicked; turning on asks nothing', async () => {
    const open = (files: number, paths: string[]): Json => ({ open: { files, participants: 1, paths } })
    h.cores = typed({ text: { types: [type('plain', 'Plain text', ['txt', 'log'], true, open(2, ['a.txt', 'b.txt'])), type('tables', 'Tables', ['csv', 'tsv'], false, open(1, ['t.csv'])), type('code', 'Code', ['js', 'ts', 'py', 'rs', 'sh'], true, open(1, ['x.ts']))] } })
    await mount()
    fireEvent.click(sw('Text or code'))
    fireEvent.click(await screen.findByRole('button', { name: 'Turn all off' }))
    expect(await screen.findByText('Turn off multiplayer for Text or code?')).toBeTruthy()
    expect(screen.getByText(turnOffMessage({ files: 3, participants: 2, paths: ['a.txt', 'b.txt', 'x.ts'] }))).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
    await settle()
    expect(h.posts).toEqual([])
    unfold('Text or code')
    fireEvent.click(sw('Text or code: Code'))
    expect(await screen.findByText('Turn off multiplayer for Code?')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
    await settle()
    fireEvent.click(sw('Text or code: Tables'))
    await waitFor(() => expect(h.posts).toHaveLength(1))
    expect(screen.queryByText(/Turn off multiplayer for/)).toBeNull()
    expect(body()).toEqual({ multiplayerTypesOff: { text: [] } })
  })

  it('guard: the files a kind’s turn-off couldn’t write are named, after a reload too, until they are written', async () => {
    const failed = { path: 't.csv', error: 'no space left on the disk' }
    const lastChange = { on: false, by: 'alice', at: 1, closed: 1, written: 0, failed: [failed] }
    h.cores = typed({ text: { types: [type('plain', 'Plain text', ['txt', 'log']), type('tables', 'Tables', ['csv', 'tsv'], false, { lastChange }), type('code', 'Code', ['js', 'ts', 'py', 'rs', 'sh'])] } })
    await mount()
    expect(screen.getByTestId('multiplayer-failed-text-tables').textContent).toBe(failedWriteBackLine({ id: 'tables', name: 'Tables', description: '' }, failed))
    cleanup()
    await mount()
    expect(screen.getByTestId('multiplayer-failed-text-tables')).toBeTruthy()
    cleanup()
    h.cores = typed({ text: { types: [type('plain', 'Plain text', ['txt', 'log']), type('tables', 'Tables', ['csv', 'tsv'], true, { lastChange: { ...lastChange, on: true, failed: [] } }), type('code', 'Code', ['js', 'ts', 'py', 'rs', 'sh'])] } })
    await mount()
    expect(screen.queryByTestId('multiplayer-failed-text-tables')).toBeNull()
  })

  it('guard: some on: it asks which way and names them; Cancel writes nothing', async () => {
    await mount()
    fireEvent.click(sw('Text or code'))
    expect(await screen.findByText('Text or code: 2 of 3 on')).toBeTruthy()
    expect(screen.getByText(/^On now: Plain text, Code\.\s+Off now: Tables\.$/)).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
    await settle()
    expect(h.posts).toEqual([])
    fireEvent.click(sw('Text or code'))
    fireEvent.click(await screen.findByRole('button', { name: 'Turn all off' }))
    await waitFor(() => expect(h.posts).toHaveLength(1))
    expect(body()).toEqual({ multiplayerTypesOff: { text: ['plain', 'tables', 'code'] } })
    expect((await within(row('text')).findByRole('status')).textContent).toBe('Text or code: off. These files open the usual way.')
    fireEvent.click(sw('Text or code'))
    fireEvent.click(await screen.findByRole('button', { name: 'Turn all on' }))
    await waitFor(() => expect(h.posts).toHaveLength(2))
    expect(body()).toEqual({ multiplayerTypesOff: { text: [] } })
  })

  it('guard: a kind on under a core that is off shows off, with no line of its own; turned on it brings the core back with its others off', async () => {
    await mount()
    unfold('CAD and 3D')
    expect(screen.queryByText('Off for agents too.')).toBeNull()
    expect(sw('CAD and 3D: .dxf drawings').getAttribute('aria-checked')).toBe('false')
    fireEvent.click(sw('CAD and 3D: .dxf drawings'))
    await waitFor(() => expect(h.posts).toHaveLength(1))
    expect(body()).toEqual({ multiplayerCores: { cad: true }, multiplayerTypesOff: { cad: ['dwg'] } })
    cleanup()
    sessionStorage.clear()
    h.cores = typed({ markdown: { on: false } })
    await mount()
    expect(row('document').textContent).not.toContain('agents too')
    fireEvent.click(sw('Document'))
    await waitFor(() => expect(h.posts).toHaveLength(2))
    expect(body()).toEqual({ multiplayerCores: { markdown: true }, multiplayerTypesOff: { markdown: [] } })
  })

  it('guard: a server whose kinds are off for people only (before the gate): one switch per core, which is for everybody', async () => {
    const spy = vi.spyOn(primaryScope(), 'serverSupports').mockImplementation((f: unknown) => String(f) !== 'docs-core-types-gate-v1')
    try {
      await mount()
      expect(document.querySelector('header')!.textContent).toContain(MULTIPLAYER_OFF_FOR_ALL)
      expect(coreSwitches().map((s) => [s.getAttribute('aria-label'), s.getAttribute('aria-checked')])).toEqual([['Document', 'true'], ['Text or code', 'true'], ['CAD and 3D', 'mixed']])
      expect(screen.queryByRole('button', { name: 'Text or code' })).toBeNull()
      expect(within(row('text')).getByText(ONE_SWITCH_LINE)).toBeTruthy()
      fireEvent.click(sw('Text or code'))
      await waitFor(() => expect(h.posts).toHaveLength(1))
      expect(body()).toEqual({ multiplayerCores: { text: false } })
    } finally {
      spy.mockRestore()
    }
  })

  it('guard: a Member sees all of it and can fold it open, and changes nothing', async () => {
    h.cores = { ...typed(), canChange: false }
    await mount()
    unfold('Text or code')
    for (const s of coreSwitches()) expect((s as HTMLButtonElement).disabled).toBe(true)
    fireEvent.click(sw('Text or code: Code'))
    await settle()
    expect(h.posts).toEqual([])
    expect(screen.getByText(MULTIPLAYER_MEMBER_LINE)).toBeTruthy()
  })
})

describe('Settings → Multiplayer: the server’s own answers (from its tests)', () => {
  // GET /cli/docs/cores as the server answers it after Tables was switched off and one file couldn't be written;
  // Board with no types of its own.
  const failed = { path: 'shut/kept.csv', error: 'Permission denied (os error 13)' }
  const fromServer = {
    ok: true, canChange: true, later: ['CSV grid', 'Word'], boardFilePreview: true,
    saves: { saveEveryChangeImmediately: false, canChange: true, running: 'grouped', restartNeeded: false, os: 'macos' },
    cores: [
      { id: 'text', name: 'Text and code core', status: 'beta', description: 'Code, config, plain text, logs, HTML/XML/SVG and diagram sources, and CSV/TSV as text.', short: 'code, config, plain text, logs, CSV/TSV as text', view: 'live', on: true,
        types: [
          { id: 'tables', name: 'Tables', extensions: ['csv', 'tsv'], on: false, open: { files: 0, participants: 0, paths: [] }, lastChange: { on: false, by: 'owner-token', at: 1798329600, closed: 2, written: 1, failed: [failed] } },
          { id: 'code', name: 'Code', extensions: ['rs'], on: true, open: { files: 1, participants: 1, paths: ['code.rs'] }, lastChange: null },
        ],
        open: { files: 1, participants: 1, paths: ['code.rs'] }, lastChange: null },
      { id: 'board', name: 'Board', status: 'beta', description: 'A whiteboard Garden for you and your agents.', short: 'the Board Garden', view: 'garden', on: true, types: [], open: { files: 0, participants: 0, paths: [] }, lastChange: null },
    ],
  }

  it('guard: a kind’s file that couldn’t be written is named; Board has one switch; nothing of it is a type write', async () => {
    h.cores = fromServer
    // Text or code, Board, and the owner's saving switch.
    await mount(3)
    expect(screen.getByTestId('multiplayer-failed-text-tables').textContent).toBe(failedWriteBackLine({ id: 'tables', name: 'Tables', description: '' }, failed))
    expect(row('text').textContent).toContain('1 of 2 on.')
    expect(screen.queryByRole('button', { name: 'Board' })).toBeNull()
    fireEvent.click(sw('Board'))
    await waitFor(() => expect(h.posts).toHaveLength(1))
    expect(body()).toEqual({ multiplayerCores: { board: false } })
  })
})

describe('Settings → Multiplayer: another server, and features that come late', () => {
  const GATE = 'docs-core-types-gate-v1'
  const without = (f: unknown): boolean => String(f) !== GATE
  afterEach(() => vi.restoreAllMocks())

  it('guard: the gate word arriving after the answer: the kinds get their switches, without a click', async () => {
    h.cores = typed()
    const spy = vi.spyOn(primaryScope(), 'serverSupports').mockImplementation(without)
    await mount()
    expect(screen.queryByRole('button', { name: 'Text or code' })).toBeNull()
    spy.mockImplementation(() => true)
    act(() => featuresArrive())
    await waitFor(() => expect(screen.getByRole('button', { name: 'Text or code' })).toBeTruthy())
  })

  it('guard: from a server with the gate to one without it, and back: each time its own switches, without a click', async () => {
    h.cores = typed()
    const spy = vi.spyOn(primaryScope(), 'serverSupports').mockImplementation(() => true)
    await mount()
    expect(screen.getByRole('button', { name: 'Text or code' })).toBeTruthy()
    const go = (id: string): void => act(() => useConnectHostStore.setState({ activeHost: { id, label: id, hostname: '127.0.0.1', port: id.charCodeAt(0) - 96, token: '' } as never }))
    spy.mockImplementation(without)
    go('b')
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Text or code' })).toBeNull())
    await waitFor(() => expect(within(row('text')).getByText(ONE_SWITCH_LINE)).toBeTruthy())
    spy.mockImplementation(() => true)
    go('c')
    await waitFor(() => expect(screen.getByRole('button', { name: 'Text or code' })).toBeTruthy())
    act(() => useConnectHostStore.setState({ activeHost: 'local' as never }))
  })
})

describe('Settings → Multiplayer: Board', () => {
  const board = (over: Json = {}, page: Json = {}): Json => answer({ cores: [core('board', 'Board', { view: 'garden', on: true, types: [type('board', 'Boards', ['k5board'])], ...over })], ...page })

  it('guard: its switch is the board itself, on for everybody or hidden', async () => {
    h.cores = board({}, { boardFilePreview: true })
    await mount(1)
    expect(row('board').textContent).toContain('Off hides your boards; they are kept.')
    expect(row('board').textContent).toContain('.k5board')
    fireEvent.click(sw('Board'))
    await waitFor(() => expect(h.posts).toHaveLength(1))
    expect(body()).toEqual({ multiplayerCores: { board: false } })
  })

  it('guard: a server that gives Board an empty list of types: one switch for the board, and never "board" in the types it writes', async () => {
    h.cores = board({ types: [] }, { boardFilePreview: true })
    await mount(1)
    expect(screen.queryByRole('button', { name: 'Board' })).toBeNull()
    fireEvent.click(sw('Board'))
    await waitFor(() => expect(h.posts).toHaveLength(1))
    expect(body()).toEqual({ multiplayerCores: { board: false } })
    await waitFor(() => expect(sw('Board').disabled).toBe(false))
    h.cores = board({ on: false, types: [] }, { boardFilePreview: true })
    act(() => events.handlers.forEach((fn) => fn({ kind: 'doc_cores_changed' })))
    await waitFor(() => expect(sw('Board').getAttribute('aria-checked')).toBe('false'))
    fireEvent.click(sw('Board'))
    await waitFor(() => expect(h.posts).toHaveLength(2))
    expect(body()).toEqual({ multiplayerCores: { board: true } })
    expect(JSON.stringify(h.posts)).not.toContain('multiplayerTypesOff')
  })

  it('guard: turning it off while boards are open asks', async () => {
    h.cores = board({ open: { files: 1, participants: 1, paths: ['a.k5board'] } })
    await mount(1)
    fireEvent.click(sw('Board'))
    expect(await screen.findByText('Turn off multiplayer for Board?')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
    await settle()
    expect(h.posts).toEqual([])
  })

  it('guard: whoever has board files off keeps them off: some on, until the owner turns all on', async () => {
    h.cores = board({}, { boardFilePreview: false })
    await mount(1)
    expect(sw('Board').getAttribute('aria-checked')).toBe('mixed')
    unfold('Board')
    expect(sw('Board: Board files in a tab').getAttribute('aria-checked')).toBe('false')
    fireEvent.click(sw('Board'))
    fireEvent.click(await screen.findByRole('button', { name: 'Turn all off' }))
    await waitFor(() => expect(h.posts).toHaveLength(1))
    // Only the board: how its files open stays what it was.
    expect(body()).toEqual({ multiplayerCores: { board: false } })
    await waitFor(() => expect(sw('Board').disabled).toBe(false))
    fireEvent.click(sw('Board: Board files in a tab'))
    await waitFor(() => expect(h.posts).toHaveLength(2))
    expect(body()).toEqual({ boardFilePreview: true })
  })

  it('guard: off, with its files off too: turning it on doesn’t turn them on', async () => {
    h.cores = board({ on: false }, { boardFilePreview: false })
    await mount(1)
    expect(sw('Board').getAttribute('aria-checked')).toBe('false')
    fireEvent.click(sw('Board'))
    await waitFor(() => expect(h.posts).toHaveLength(1))
    expect(body()).toEqual({ multiplayerCores: { board: true } })
  })

  it('guard: board files are the owner’s: an Admin can’t change them, nor all of Board while they are off', async () => {
    h.cores = board({}, { boardFilePreview: false, saves: { saveEveryChangeImmediately: false, canChange: false, running: 'grouped', restartNeeded: false, os: 'macos' } })
    await mount(2)
    unfold('Board')
    expect([sw('Board').disabled, sw('Board: Boards').disabled, sw('Board: Board files in a tab').disabled]).toEqual([true, false, true])
    // Said where it is seen, at each locked switch.
    expect(within(row('board')).getAllByText(SAVE_IMMEDIATELY_OWNER_LINE)).toHaveLength(2)
  })

  it('guard: follows another window: the settings refetch every window gets reads it again', async () => {
    h.cores = board({}, { boardFilePreview: false })
    await mount(1)
    h.cores = board({}, { boardFilePreview: true })
    act(() => useSettingsStore.setState({ boardFilePreview: true }))
    await waitFor(() => expect(sw('Board').getAttribute('aria-checked')).toBe('true'))
  })
})

describe('Settings → Multiplayer: samples', () => {
  it('guard: the switches that play samples are folded away at the end, for whoever can change the page', async () => {
    await mount()
    const fold = screen.getByRole('button', { name: 'Try it with samples' })
    expect(fold.getAttribute('aria-expanded')).toBe('false')
    expect(screen.queryByTestId('multiplayer-live-workbook')).toBeNull()
    fireEvent.click(fold)
    expect(screen.getByTestId('multiplayer-live-workbook')).toBeTruthy()
  })
})

describe('Settings → Cores → Multiplayer: Save every change immediately (kit v0.23.0)', () => {
  const saves = (over: Json = {}): Json => ({ saveEveryChangeImmediately: false, canChange: true, running: 'grouped', restartNeeded: false, os: 'macos', ...over })
  async function mountWith(): Promise<void> {
    render(<MultiplayerSection />)
    await waitFor(() => expect(coreSwitches()).toHaveLength(4))
  }

  it('the owner sees it off by default, says it takes effect after a restart, and posts exactly the setting', async () => {
    h.cores = answer({ saves: saves() })
    await mountWith()
    const toggle = sw(SAVE_IMMEDIATELY_NAME)
    expect(toggle.getAttribute('aria-checked')).toBe('false')
    expect(toggle.disabled).toBe(false)
    for (const line of [SAVE_IMMEDIATELY_OFF_LINE, SAVE_IMMEDIATELY_ON_LINE, SAVE_IMMEDIATELY_WHEN_LINE]) expect(within(row('save-immediately')).getByText(line)).toBeTruthy()
    expect(screen.queryByTestId('multiplayer-saves-restart')).toBeNull()
    h.cores = answer({ saves: saves({ saveEveryChangeImmediately: true, restartNeeded: true }) })
    fireEvent.click(toggle)
    await waitFor(() => expect(sw(SAVE_IMMEDIATELY_NAME).getAttribute('aria-checked')).toBe('true'))
    expect(h.posts).toEqual([{ route: 'settings/update', body: { docsSaveImmediately: true } }])
    expect(screen.getByTestId('multiplayer-saves-restart').textContent).toBe(SAVE_IMMEDIATELY_RESTART_LINE)
    expect(screen.queryByText(SAVE_IMMEDIATELY_WHEN_LINE)).toBeNull()
  })

  it('says what saving every change costs on the server’s kind of drive, as measured', async () => {
    expect(saveImmediatelyNumbers('macos')).toContain('Save every change: safest, but about 10× slower to save on this kind of drive (measured).')
    expect(saveImmediatelyNumbers('linux')).toContain(
      'Save every change: safest, but up to 5× slower to save on this kind of drive, about the same on server drives with power-loss protection (measured).',
    )
    expect(saveImmediatelyNumbers(null)).toContain('measured up to 10× on a Mac, up to 5× on Linux')
    for (const os of ['macos', 'linux', null]) {
      expect(saveImmediatelyNumbers(os)).toContain('0.03–0.25 s to 0.7–0.9 s')
    }
    h.cores = answer({ saves: saves({ os: 'linux' }) })
    await mountWith()
    expect(within(row('save-immediately')).getByText(SAVE_IMMEDIATELY_ON_LINE).title).toBe(saveImmediatelyNumbers('linux'))
  })

  it('is the owner’s alone: disabled with a line for anyone else, and a click writes nothing', async () => {
    h.cores = answer({ saves: saves({ canChange: false }) })
    await mountWith()
    expect(sw(SAVE_IMMEDIATELY_NAME).disabled).toBe(true)
    expect(screen.getByTestId('multiplayer-saves-owner-line').textContent).toBe(SAVE_IMMEDIATELY_OWNER_LINE)
    fireEvent.click(sw(SAVE_IMMEDIATELY_NAME))
    await settle()
    expect(h.posts).toEqual([])
  })

  it('has no row on a server from before it, and a malformed one is an error, never a guess', async () => {
    h.cores = answer()
    render(<MultiplayerSection />)
    await waitFor(() => expect(coreSwitches()).toHaveLength(3))
    expect(screen.queryByRole('switch', { name: SAVE_IMMEDIATELY_NAME })).toBeNull()
    expect(() => parseDocCores(answer({ saves: saves({ running: 'sometimes' }) }))).toThrow(/running/)
    expect(() => parseDocCores(answer({ saves: saves({ canChange: 'yes' }) }))).toThrow(/canChange/)
    expect(parseDocCores(answer({ saves: saves({ running: null }) })).saves?.running).toBeNull()
    expect(parseDocCores(answer({ saves: saves({ os: undefined }) })).saves?.os).toBeNull()
    expect(() => parseDocCores(answer({ saves: saves({ os: 7 }) }))).toThrow(/os/)
  })

  it('is found by searching for saving, apart from the cores', () => {
    expect(searchManifest(SAVE_IMMEDIATELY_MANIFEST, 'save every change').map((e) => e.id)).toEqual(['multiplayer.save-immediately'])
    expect(searchManifest(SAVE_IMMEDIATELY_MANIFEST, 'disk').map((e) => e.id)).toEqual(['multiplayer.save-immediately'])
    expect(searchManifest(MULTIPLAYER_MANIFEST, 'disk')).toEqual([])
  })
})

describe('Settings → Multiplayer on a server without multiplayer cores', () => {
  it('shows only the new editors’ switches: no cores, no read, no error', async () => {
    const spy = vi.spyOn(primaryScope(), 'serverSupports').mockImplementation((f: unknown) => String(f) !== 'docs-cores-v1')
    try {
      render(<MultiplayerSection />)
      await act(async () => {
        await new Promise((r) => setTimeout(r, 0))
      })
      expect(screen.getByTestId('multiplayer-section').getAttribute('data-cores')).toBe('none')
      expect(screen.getByText(MULTIPLAYER_EDITORS_ONLY_INTRO)).toBeTruthy()
      expect(screen.getByTestId('editor-preview-switches')).toBeTruthy()
      expect(screen.getAllByRole('switch').map((s) => s.getAttribute('aria-label'))).toEqual(['New markdown editor (Beta)', 'New code editor (Beta)'])
      expect(screen.queryByTestId('multiplayer-cores')).toBeNull()
      expect(screen.queryByTestId('multiplayer-error')).toBeNull()
      expect(screen.queryByTestId('multiplayer-loading')).toBeNull()
      expect(screen.queryByRole('alert')).toBeNull()
      expect(h.gets).toEqual([])
    } finally {
      spy.mockRestore()
    }
  })

  it('search finds both switches with or without the cores; the cores only with them', () => {
    // Settings indexes the cores only with them, and the switches always (Settings.groups.test).
    for (const entries of [[...MULTIPLAYER_MANIFEST, ...EDITOR_PREVIEW_MANIFEST], EDITOR_PREVIEW_MANIFEST]) {
      for (const [q, id] of [['New markdown editor', 'multiplayer.new-markdown-editor'], ['New code editor', 'multiplayer.new-code-editor']]) {
        expect(searchManifest(entries, q).map((e) => e.id)).toContain(id)
      }
    }
    expect(EDITOR_PREVIEW_MANIFEST.every((e) => e.section === 'multiplayer')).toBe(true)
  })

  it('the cores page keeps the switches card too', async () => {
    render(<MultiplayerSection />)
    await screen.findByTestId('multiplayer-group-together')
    expect(screen.getByTestId('editor-preview-switches')).toBeTruthy()
  })
})
