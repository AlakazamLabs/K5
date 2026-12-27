// @vitest-environment jsdom
//
// A real deck in the file tab. `fs/read-file` refuses a .pptx (a zip: NUL
// bytes), which locks the text path; with the Slides core on, the tab shows
// the deck's slides anyway, and nothing flashes the binary page while the
// daemon is still saying which view the file has. Its neighbours keep their
// views: a .dxf its drawing, a .dwg the binary page, a text timeline its text
// with the live switch, and a binary timeline or scene opens on its live view.

import '../../../../vendor/k2-mpc-base/client/test/jsdom-shims'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'

type Body = string | Uint8Array

const h = vi.hoisted(() => ({
  files: new Map<string, string | Uint8Array>(),
  on: true,
  hold: null as Promise<void> | null,
  previewFail: null as Error | null,
  gets: [] as string[],
}))

/** Which core the daemon names for a file (by its extension, as docs/cores does). */
const coreFor = (path: string): string => {
  const ext = path.slice(path.lastIndexOf('.') + 1).toLowerCase()
  if (ext === 'pptx') return 'slides'
  if (ext === 'otio' || ext === 'fcpxml' || ext === 'prproj') return 'timeline'
  if (ext === 'blend') return 'blend'
  if (ext === 'dxf' || ext === 'dwg') return 'cad'
  return 'any-file'
}

vi.mock('@/lib/daemon-cli', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/daemon-cli')>()
  const { DaemonHttpError } = await import('@/lib/daemon-http-error')
  return {
    ...actual,
    daemonCliGet: async (_scope: unknown, route: string, params: Record<string, unknown>) => {
      h.gets.push(route)
      const path = String(params?.path ?? '')
      if (route === 'fs/read-file') {
        const body = h.files.get(path)
        if (body === undefined) throw new DaemonHttpError('File not found', 404, 'not_found')
        if (typeof body === 'string') return { content: body }
        // As the server reads: a NUL byte in the first 8 KB is binary, then it must be UTF-8.
        if (body.subarray(0, 8192).includes(0)) throw new DaemonHttpError('Cannot read binary file', 400, 'binary')
        try {
          return { content: new TextDecoder('utf-8', { fatal: true }).decode(body) }
        } catch {
          throw new DaemonHttpError('Cannot read binary file', 400, 'not_utf8')
        }
      }
      if (route === 'docs/cores') {
        if (h.hold) await h.hold
        return { ok: true, cores: [], file: { core: coreFor(path), on: h.on, liveView: false } }
      }
      if (route === 'docs/preview') {
        if (h.previewFail) throw h.previewFail
        if (!params.container) {
          return {
            ok: true,
            kind: 'deck',
            rev: 1,
            page: { w: 16, h: 9, unit: 'emu' },
            containers: [{ key: '@sld:256', position: 1, title: 'Title', hidden: false, render_hash: 'aa', previews: { thumb: 'ready', full: 'ready' } }],
          }
        }
        return { state: 'ready', render_hash: 'aa', base64: btoa('img'), mime: 'image/webp', size: { w: 320, h: 180 } }
      }
      throw new Error(`unexpected route ${route}`)
    },
    daemonCliPost: vi.fn(async () => ({})),
  }
})
vi.mock('@/stores/session-events', async (orig) => ({
  ...(await orig<typeof import('@/stores/session-events')>()),
  onDocCoresChanged: () => () => undefined,
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
// CodeMirror doesn't type in jsdom: a textarea stands in.
vi.mock('./CodeEditor', () => ({
  getLanguageName: () => 'Plain Text',
  CodeEditor: (props: { code: string; onChange?: (c: string) => void }) => (
    <textarea data-testid="fake-editor" value={props.code} onChange={(e) => props.onChange?.(e.target.value)} />
  ),
}))
// The real live views open the docs socket; the entry's choice is what's tested here.
// The timeline stub keeps the live header's File | Live switch, so "Back to the file" can be pressed.
vi.mock('@/components/LiveView/timeline/TimelineLive', async () => {
  const { LiveEntrySwitch } = await import('@/components/LiveView/LiveEntrySwitch')
  return { default: () => <div data-testid="stub-timeline-live"><LiveEntrySwitch /></div> }
})
vi.mock('@/components/LiveView/scene/SceneLive', () => ({ default: () => <div data-testid="stub-scene-live" /> }))

import { DaemonHttpError } from '@/lib/daemon-http-error'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { DXF_FIXTURE } from './dxfFixture'
import { FileViewerPane } from './FileViewerPane'
import { TEXT_LOCK_KEPT_MESSAGE, TEXT_LOCK_MESSAGES } from './textLock'

const DECK = new Uint8Array(readFileSync(resolve(__dirname, '../../lib/templates/blank.pptx')))
const bytes = (s: string): Uint8Array => Uint8Array.from(s, (c) => c.charCodeAt(0))
const q = (id: string): HTMLElement | null => document.querySelector(`[data-testid="${id}"]`)
const pane = (filePath: string) => renderInPrimaryRoom(<FileViewerPane filePath={filePath} paneId="p" paneGroupId="g" tabId="t" />)
const put = (path: string, body: Body): void => void h.files.set(path, body)
const readsOf = (route: string): number => h.gets.filter((r) => r === route).length

/** Hold docs/cores until `release()`: the tab is still checking. */
function holdCores(): () => Promise<void> {
  let release!: () => void
  h.hold = new Promise<void>((r) => (release = r))
  return async () => {
    await act(async () => {
      release()
      h.hold = null
    })
  }
}

/** Records whether the binary page was ever drawn. */
function watchFor(id: string): { seen: () => boolean; stop: () => void } {
  let seen = q(id) !== null
  const mo = new MutationObserver(() => void (seen = seen || q(id) !== null))
  mo.observe(document.body, { childList: true, subtree: true, attributes: true })
  return { seen: () => seen, stop: () => mo.disconnect() }
}

beforeEach(() => {
  h.files.clear()
  h.on = true
  h.hold = null
  h.previewFail = null
  h.gets = []
  let n = 0
  vi.stubGlobal('URL', Object.assign(URL, { createObjectURL: vi.fn(() => `blob:${++n}`), revokeObjectURL: vi.fn() }))
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

describe('file tab: a real deck', () => {
  it('guard: the fixture is a real deck that read-file refuses as binary', () => {
    expect(DECK[0]).toBe(0x50) // "PK": a zip
    expect(DECK.subarray(0, 8192).includes(0)).toBe(true)
  })

  it('guard: a .pptx with the Slides core on shows its slides, never the binary page, and nothing flashes while the core is asked', async () => {
    put('/ws/review.pptx', DECK)
    const release = holdCores()
    const binary = watchFor('file-viewer-text-lock')
    pane('/ws/review.pptx')
    await waitFor(() => expect(readsOf('fs/read-file')).toBe(1))
    await waitFor(() => expect(screen.queryByText('Loading...')).toBeNull())
    expect(await screen.findByText('Checking…')).toBeTruthy()
    expect(q('file-viewer-text-lock')).toBeNull()
    await release()
    await waitFor(() => expect(q('file-viewer-deck')).not.toBeNull())
    expect(await screen.findByTestId('deck-preview')).toBeTruthy()
    expect(screen.queryByText('Checking…')).toBeNull()
    expect(binary.seen()).toBe(false)
    binary.stop()
  })

  it('guard: a .pptx with the Slides core off keeps the binary page', async () => {
    h.on = false
    put('/ws/review.pptx', DECK)
    pane('/ws/review.pptx')
    const lock = await screen.findByTestId('file-viewer-text-lock')
    expect(lock.dataset.reason).toBe('unreadable')
    expect(lock.textContent).toContain(TEXT_LOCK_MESSAGES.unreadable)
    expect(q('file-viewer-deck')).toBeNull()
  })

  it('guard: unsaved text kept from a file that turned binary still wins over the deck', async () => {
    put('/ws/review.pptx', 'first draft\n')
    const release = holdCores()
    pane('/ws/review.pptx')
    const editor = (await screen.findByTestId('fake-editor')) as HTMLTextAreaElement
    fireEvent.change(editor, { target: { value: 'first draft\nmy unsaved line\n' } })
    await screen.findByText('Modified')
    put('/ws/review.pptx', DECK)
    fireEvent.click(screen.getByTitle('Refresh'))
    await waitFor(() => expect(q('file-viewer-kept-text')).not.toBeNull())
    await release()
    await waitFor(() => expect(readsOf('docs/cores')).toBeGreaterThanOrEqual(1))
    await act(async () => new Promise((r) => setTimeout(r, 20)))
    expect(q('file-viewer-text-lock')?.textContent).toContain(TEXT_LOCK_KEPT_MESSAGE)
    expect((q('file-viewer-kept-text') as HTMLTextAreaElement).value).toBe('first draft\nmy unsaved line\n')
    expect(q('file-viewer-deck')).toBeNull()
  })

  it('guard: a deck the server can’t draw offers what the binary page does, with the preview’s words', async () => {
    h.previewFail = new DaemonHttpError('Slide previews are not drawn on this server', 503, 'renderer_down')
    put('/ws/review.pptx', DECK)
    pane('/ws/review.pptx')
    const failed = await screen.findByTestId('deck-preview-error')
    expect(failed.textContent).toContain('Slide previews are not drawn on this server')
    expect(within(failed).getByRole('button', { name: /Finder|Explorer|Files|file manager/ })).toBeTruthy()
    expect(q('file-viewer-deck')).not.toBeNull()
  })
})

describe('file tab: the deck’s neighbours, cores on', () => {
  it('guard: a .dxf keeps its drawing view', async () => {
    put('/ws/bracket.dxf', DXF_FIXTURE)
    pane('/ws/bracket.dxf')
    expect(await screen.findByTestId('dxf-svg')).toBeTruthy()
    expect(q('file-viewer-text-lock')).toBeNull()
  })

  it('guard: a .dxf draws with its core off too: the app’s own viewer needs no core', async () => {
    h.on = false
    put('/ws/plan.dxf', DXF_FIXTURE)
    pane('/ws/plan.dxf')
    expect(await screen.findByTestId('dxf-svg')).toBeTruthy()
    expect(q('file-viewer-text-lock')).toBeNull()
  })

  // Turns into the drawing view once .dwg is drawn here: change only this assertion.
  it('guard: a .dwg has no view here yet: the binary page (turns into the drawing view once .dwg is drawn)', async () => {
    put('/ws/floor-plan.dwg', bytes('AC1032\u0000\u0000\u0000\u0000drawing'))
    pane('/ws/floor-plan.dwg')
    const lock = await screen.findByTestId('file-viewer-text-lock')
    expect(lock.dataset.reason).toBe('unreadable')
  })

  it.each([
    ['/ws/edits/rough-cut.otio', '{"OTIO_SCHEMA": "Timeline.1", "name": "Rough cut"}\n'],
    ['/ws/edits/rough-cut.fcpxml', '<?xml version="1.0" encoding="UTF-8"?>\n<fcpxml version="1.10"/>\n'],
  ])('guard: a text timeline (%s) shows its text with the live switch row', async (path, text) => {
    put(path, text)
    pane(path)
    const entry = await screen.findByTestId('live-timeline-entry')
    expect(entry.dataset.source).toBe('real')
    expect(entry.dataset.mode).toBe('file')
    expect(q('live-timeline-switch-row')).not.toBeNull()
    expect(q('fake-editor')).not.toBeNull()
    expect(q('stub-timeline-live')).toBeNull()
    expect(q('file-viewer-text-lock')).toBeNull()
  })

  it.each([
    ['timeline', '/ws/edits/rough-cut.prproj', bytes('\u001f\u008b\u0008\u0000\u0000\u0000\u0000\u0000project')],
    ['scene', '/ws/living-room.blend', bytes('BLENDER-v300REND\u0000\u0000\u0000\u0000scene')],
  ] as const)('guard: a binary %s (%s) opens on its live view', async (type, path, body) => {
    put(path, body)
    pane(path)
    const entry = await screen.findByTestId(`live-${type}-entry`)
    expect(entry.dataset.source).toBe('real')
    await waitFor(() => expect(entry.dataset.mode).toBe('live'))
    expect(await screen.findByTestId(`stub-${type}-live`)).toBeTruthy()
    expect(q(`live-${type}-switch-row`)).toBeNull()
  })

  it('guard: unsaved text kept from a timeline that turned binary stays in front of the live view', async () => {
    const path = '/ws/edits/rough-cut.otio'
    put(path, '{"OTIO_SCHEMA": "Timeline.1"}\n')
    pane(path)
    const editor = (await screen.findByTestId('fake-editor')) as HTMLTextAreaElement
    fireEvent.change(editor, { target: { value: '{"OTIO_SCHEMA": "Timeline.1", "name": "my unsaved cut"}\n' } })
    await screen.findByText('Modified')
    put(path, bytes('\u001f\u008b\u0008\u0000\u0000\u0000\u0000\u0000timeline'))
    fireEvent.click(screen.getByTitle('Refresh'))
    await waitFor(() => expect(q('file-viewer-kept-text')).not.toBeNull())
    await act(async () => new Promise((r) => setTimeout(r, 20)))
    expect(screen.getByTestId('live-timeline-entry').dataset.mode).toBe('file')
    expect(q('stub-timeline-live')).toBeNull()
    expect((q('file-viewer-kept-text') as HTMLTextAreaElement).value).toBe('{"OTIO_SCHEMA": "Timeline.1", "name": "my unsaved cut"}\n')
  })

  it('guard: from the live view a binary timeline opened on, File shows the file; once it reads as text and turns binary again, the kept text shows, not the live view', async () => {
    const path = '/ws/edits/rough-cut.otio'
    put(path, bytes('\u001f\u008b\u0008\u0000\u0000\u0000\u0000\u0000timeline'))
    pane(path)
    const entry = await screen.findByTestId('live-timeline-entry')
    await waitFor(() => expect(entry.dataset.mode).toBe('live'))
    fireEvent.click(within(await screen.findByTestId('stub-timeline-live')).getByTitle('Back to the file'))
    await waitFor(() => expect(screen.getByTestId('live-timeline-entry').dataset.mode).toBe('file'))
    expect(q('stub-timeline-live')).toBeNull()
    expect(q('file-viewer-text-lock')?.dataset.reason).toBe('unreadable')
    put(path, '{"OTIO_SCHEMA": "Timeline.1"}\n')
    fireEvent.click(screen.getByTitle('Refresh'))
    const editor = (await screen.findByTestId('fake-editor')) as HTMLTextAreaElement
    expect(screen.getByTestId('live-timeline-entry').dataset.mode).toBe('file')
    fireEvent.change(editor, { target: { value: '{"OTIO_SCHEMA": "Timeline.1", "name": "my unsaved cut"}\n' } })
    await screen.findByText('Modified')
    put(path, bytes('\u001f\u008b\u0008\u0000\u0000\u0000\u0000\u0000timeline'))
    fireEvent.click(screen.getByTitle('Refresh'))
    await waitFor(() => expect(q('file-viewer-kept-text')).not.toBeNull())
    await act(async () => new Promise((r) => setTimeout(r, 20)))
    expect(screen.getByTestId('live-timeline-entry').dataset.mode).toBe('file')
    expect(q('stub-timeline-live')).toBeNull()
  })
})
