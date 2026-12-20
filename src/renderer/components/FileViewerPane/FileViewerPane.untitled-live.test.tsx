// @vitest-environment jsdom
//
// A new document (Cmd+N: an Untitled tab, not a file until its first save)
// with the Text core on. The daemon names the core from the path alone, so it
// says "live" for a file that isn't there yet; the tab must not open the Live
// editor on it (the daemon refuses `not_found`, and the tab would be stuck
// on "This file is gone." / "Live editing stopped."). Pinned here, for both
// today's editor and the new code editor:
//   - the Untitled tab stays on the plain editor, never dials the live socket,
//     and can be typed in and saved (the first save is `fs/create-untitled`);
//   - after that first save the file is there, and live starts on it.

import '../../../../vendor/k2-mpc-base/client/test/jsdom-shims'
import React from 'react'
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react'
import { DaemonHttpError } from '@/lib/daemon-http-error'

const h = vi.hoisted(() => ({
  files: new Map<string, string>(),
  gets: [] as Array<{ route: string; path?: string }>,
  posts: [] as Array<{ route: string; body: Record<string, unknown> }>,
  dials: [] as string[],
}))

vi.mock('@/lib/daemon-cli', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/daemon-cli')>()
  return {
    ...actual,
    daemonCliGet: async (_scope: unknown, route: string, q: { path?: string }) => {
      h.gets.push({ route, path: q?.path })
      if (route === 'fs/read-file') {
        const text = h.files.get(q.path!)
        if (text === undefined) throw new DaemonHttpError('File not found', 400, 'not_found')
        return { content: text }
      }
      // The daemon's answer from the name alone: the Text core is on.
      if (route === 'docs/cores') return { ok: true, cores: [], file: { core: 'text', on: true, liveView: true } }
      throw new Error(`unexpected route ${route}`)
    },
    daemonCliPost: async (_scope: unknown, route: string, body: Record<string, unknown>) => {
      h.posts.push({ route, body })
      if (route === 'fs/create-untitled') {
        const path = `${body.dir}/${body.prefer}`
        if (h.files.has(path)) throw new Error(`create-untitled over an existing file ${path}`)
        h.files.set(path, body.content as string)
        return { name: body.prefer }
      }
      if (route === 'fs/write-file') {
        h.files.set(body.path as string, body.content as string)
        return { success: true }
      }
      throw new Error(`unexpected POST ${route}`)
    },
  }
})
vi.mock('@/stores/session-events', async (orig) => ({
  ...(await orig<typeof import('@/stores/session-events')>()),
  onDocCoresChanged: () => () => undefined,
}))
vi.mock('@/lib/host-file-text-poll', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/host-file-text-poll')>()),
  startHostFileTextPoll: () => () => undefined,
}))
// The daemon's live socket: an open of a path with no file is refused
// `not_found` before any welcome (target.rs), else the file's text.
vi.mock('@/lib/docs-live-daemon', async () => {
  const { LiveConnectError, parseClose } = await import('@/lib/docs-live-transport')
  return {
    createDaemonLiveTransport: (_scope: unknown, doc: { path: string }) => {
      let open = false
      return {
        get open() {
          return open
        },
        async connect() {
          h.dials.push(doc.path)
          const text = h.files.get(doc.path)
          if (text === undefined) throw new LiveConnectError(parseClose({ type: 'closed', reason: 'not_found', retry: false }))
          open = true
          return { root: 'source', version: 1, text, client: 7, self: 'person:owner', rights: 'edit' }
        },
        send() {},
        onFrame: () => () => undefined,
        onClose: () => () => undefined,
        close() {
          open = false
        },
      }
    },
  }
})
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('./CodeEditor', async (importOriginal) => ({
  ...(await importOriginal<typeof import('./CodeEditor')>()),
  CodeEditor: (props: { code: string; onChange?: (c: string) => void }) => (
    <textarea data-testid="fake-editor" value={props.code} onChange={(e) => props.onChange?.(e.target.value)} />
  ),
}))

import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { setEditorPreview } from '@/lib/editor/preview-switch'
import { useTabsStore, type Tab } from '@/stores/tabs'
import { FileViewerPane, type FileViewerHandle } from './FileViewerPane'

const UNTITLED = '/ws/Untitled'

beforeAll(async () => {
  await import('@/components/Editor/EditorTab')
  await import('@/components/Editor/live/LiveEditorFile')
  await import('./LiveDocPane')
}, 30_000)

beforeEach(() => {
  h.files = new Map()
  h.gets = []
  h.posts = []
  h.dials = []
  const tab: Tab = {
    id: 't',
    title: 'Untitled',
    mosaicTree: 'pg',
    paneGroups: new Map([['pg', { id: 'pg', activeItemIndex: 0, items: [{ id: 'i', type: 'file-viewer', data: { filePath: UNTITLED }, pinned: true }] }]]),
  }
  useTabsStore.setState({ tabs: [tab], activeTabId: 't' })
})
afterEach(() => {
  cleanup()
  window.localStorage.clear()
  useTabsStore.setState({ tabs: [], activeTabId: null, splitCount: 1, extraGroups: [], activeGroupIndex: 0 })
})

/** Any live editor on screen: today's Live view, or the new editor's live file. */
const liveOnScreen = (): Element | null => document.querySelector('[data-testid="file-viewer-live"], [data-testid="live-doc-view"], [data-testid="ed-live-file"]')

async function openUntitled(): Promise<React.RefObject<FileViewerHandle | null>> {
  const ref = React.createRef<FileViewerHandle | null>()
  renderInPrimaryRoom(<FileViewerPane filePath={UNTITLED} paneId="pg" paneGroupId="pg" tabId="t" commandRef={ref} />)
  // The core's answer and the (refused) first read are both in.
  await waitFor(() => expect(h.gets.some((g) => g.route === 'docs/cores' && g.path === UNTITLED)).toBe(true))
  await waitFor(() => expect(h.gets.some((g) => g.route === 'fs/read-file' && g.path === UNTITLED)).toBe(true))
  await act(async () => {
    await new Promise((r) => setTimeout(r, 50))
  })
  return ref
}

describe.each([
  ['today’s editor', false],
  ['the new code editor', true],
])('Cmd+N with the Text core on (%s)', (_name, newEditor) => {
  it('stays on the plain editor, can be typed in and saved, and goes live after the first save', async () => {
    if (newEditor) setEditorPreview('code', true)
    const ref = await openUntitled()

    // Not live: no live editor, no live socket dialled, no "gone" words.
    expect(liveOnScreen()).toBeNull()
    expect(h.dials).toEqual([])
    expect(document.body.textContent).not.toContain('This file is gone.')
    expect(document.body.textContent).not.toContain('Live editing stopped.')

    // Typed in and saved: the first save creates the file.
    const editor = (await screen.findByTestId('fake-editor', {}, { timeout: 5000 })) as HTMLTextAreaElement
    fireEvent.change(editor, { target: { value: 'hello\n' } })
    await waitFor(() => expect((screen.getByTestId('fake-editor') as HTMLTextAreaElement).value).toBe('hello\n'))
    expect(liveOnScreen()).toBeNull()
    await act(async () => {
      await ref.current!.save()
    })
    expect(h.posts.filter((p) => p.route === 'fs/create-untitled').map((p) => p.body)).toEqual([{ dir: '/ws', prefer: 'Untitled', taken: [], content: 'hello\n' }])
    expect(h.posts.filter((p) => p.route === 'fs/write-file')).toEqual([])
    expect(h.files.get(UNTITLED)).toBe('hello\n')

    // The file is there now: live starts on it.
    await waitFor(() => expect(liveOnScreen()).not.toBeNull(), { timeout: 5000 })
    await waitFor(() => expect(h.dials).toEqual([UNTITLED]))
    if (newEditor) await waitFor(() => expect(screen.getByTestId('ed-live-file').dataset.liveState).toBe('live'))
    else await waitFor(() => expect(screen.getByTestId('live-doc-view').dataset.state).toBe('live'))
    expect(document.body.textContent).not.toContain('This file is gone.')
  }, 20_000)
})

describe('a file that is there', () => {
  it('still opens live straight away (the read is OK)', async () => {
    h.files.set('/ws/notes.txt', 'on disk\n')
    renderInPrimaryRoom(<FileViewerPane filePath="/ws/notes.txt" paneId="pg" tabId="t" />)
    await waitFor(() => expect(screen.getByTestId('live-doc-view').dataset.state).toBe('live'), { timeout: 5000 })
    expect(h.dials).toEqual(['/ws/notes.txt'])
  })
})
