// @vitest-environment jsdom
//
// Settings → Workspaces: a heartbeat's instructions are open with unsaved
// words when another workspace is chosen. The words belong to the file they
// were typed in: they are saved there, or kept as that file's draft. The other
// workspace's file, there or not, isn't touched.

import 'fake-indexeddb/auto'
import { createHash } from 'node:crypto'
import { IDBFactory } from 'fake-indexeddb'
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { EditorView } from '@codemirror/view'

const daemonCliGet = vi.hoisted(() => vi.fn())
const daemonCliPost = vi.hoisted(() => vi.fn())
vi.mock('@/lib/daemon-cli', async (orig) => ({ ...(await orig<typeof import('@/lib/daemon-cli')>()), daemonCliGet, daemonCliPost }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
vi.mock('@/lib/daemon-settings', () => ({ settingsGet: vi.fn(async () => ({})), settingsUpdate: vi.fn(async () => ({})), settingsReset: vi.fn() }))
vi.mock('@/components/Presence/PresenceKickButton', () => ({ fetchViewerRole: vi.fn(async () => 'owner') }))
vi.mock('@/hooks/useResolvedAgentCommand', () => ({ useResolvedAgentCommand: () => ({ command: 'claude', args: [] }) }))
vi.mock('@/components/AIFileEditor/AIFileEditor', () => ({ AIFileEditor: (p: { preview: React.ReactNode }) => <>{p.preview}</> }))
vi.mock('@/components/HeartbeatsPanel/RemindersList', () => ({ RemindersList: () => null }))

import { DaemonHttpError } from '@/lib/daemon-http-error'
import { setEditorPreview } from '@/lib/editor/preview-switch'
import { getDraft, resetDraftsForTests } from '@/lib/editor/save-model/drafts'
import { primaryScope } from '@/kessel/server-scope'
import { useProjectsStore } from '@/stores/projects'
import { useSettingsStore } from '@/stores/settings'
import { ProjectsSection } from './ProjectsSection'

const REL = '.k2/heartbeats/daily/WAKEUP.md'
const ONE = `/w/one/${REL}`
const TWO = `/w/two/${REL}`
const sha = (text: string): string => createHash('sha256').update(text).digest('hex')
/** The server's files, and the folders they can be in. */
const disk = new Map<string, string>()
const folders = new Set<string>()
const folder = (path: string): string => path.slice(0, path.lastIndexOf('/'))
const pause = (ms: number): Promise<void> => act(async () => void (await new Promise((r) => setTimeout(r, ms))))
const realClientWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientWidth')

beforeAll(async () => {
  await import('@/components/FileViewerPane/CodeEditor')
  await import('@/components/Editor/EditorFile')
}, 60_000)

beforeEach(() => {
  globalThis.indexedDB = new IDBFactory()
  resetDraftsForTests()
  disk.clear()
  folders.clear()
  folders.add(folder(ONE))
  disk.set(ONE, 'one\n')
  Object.defineProperty(HTMLElement.prototype, 'clientWidth', {
    configurable: true,
    get(this: HTMLElement) { return this.dataset.workspacesLayout ? 1200 : 0 },
  })
  vi.stubGlobal('ResizeObserver', class { observe(): void {} unobserve(): void {} disconnect(): void {} })
  daemonCliGet.mockReset().mockImplementation(async (_scope: unknown, route: string, q?: { path?: string; project?: string }) => {
    if (route === 'fs/read-file') {
      const content = disk.get(q!.path!)
      if (content === undefined) throw new DaemonHttpError('File not found', 400, 'not_found', null, { error: 'File not found', code: 'not_found' })
      return { path: q!.path, content }
    }
    if (route === 'heartbeat/list')
      return [{ id: `h-${q!.project}`, projectId: q!.project, name: 'daily', frequency: 'daily', specJson: '{}', scheduleText: 'Daily 9 AM', wakeupPath: REL, enabled: true, lastFired: null, createdAt: 0, useWorkspaceSession: false, lastSessionId: null, consecutiveFailures: 0, nextRetryAt: null, disabledReason: null }]
    return {}
  })
  // `fs/write-file`: its check (fs_routes.rs expect_unchanged), then the write,
  // which makes no folder (fs_replace.rs).
  daemonCliPost.mockReset().mockImplementation(async (_scope: unknown, route: string, b: { path: string; content: string; expect?: string }) => {
    if (route !== 'fs/write-file') return { success: true }
    const now = disk.get(b.path)
    const code = b.expect === 'absent' ? (now === undefined ? null : 'file_exists') : now === undefined ? 'file_missing' : b.expect === sha(now) ? null : 'file_changed'
    if (code) throw new DaemonHttpError('conflict', 409, code, null, { code, ...(now === undefined ? {} : { current: { sha256: sha(now), content: now } }) })
    if (!folders.has(folder(b.path))) throw new DaemonHttpError('No such file or directory (os error 2)', 400, null, null, {})
    disk.set(b.path, b.content)
    return { success: true }
  })
  const ws = (id: string): Record<string, unknown> => ({ id, name: id, path: `/w/${id}`, color: '#3b82f6', workspaces: [], pinned: 0, focusGroupId: null })
  useProjectsStore.setState({ projects: [ws('one'), ws('two')] } as never)
  useSettingsStore.setState({ initialProjectId: 'one', initialWorkspaceTab: 'schedule', projectsPage: null })
})

afterEach(async () => {
  cleanup()
  await pause(300)
  vi.unstubAllGlobals()
  if (realClientWidth) Object.defineProperty(HTMLElement.prototype, 'clientWidth', realClientWidth)
  window.localStorage.clear()
  useSettingsStore.setState({ initialProjectId: null, initialWorkspaceTab: null, projectsPage: null })
  useProjectsStore.setState({ projects: [] } as never)
})

describe.each([
  ["today's editor", false],
  ['the new editor', true],
])('unsaved words in a heartbeat, another workspace chosen (%s)', (_name, preview) => {
  const typeThenChooseTwo = async (meanwhile?: () => void): Promise<void> => {
    if (preview) setEditorPreview('markdown', true)
    const { container } = render(<ProjectsSection />)
    fireEvent.click(await screen.findByRole('button', { name: 'Configure Wakeup' }, { timeout: 10_000 }))
    if (!preview) fireEvent.click(await screen.findByRole('button', { name: 'Edit' }, { timeout: 10_000 }))
    await waitFor(() => expect(container.querySelector('.cm-editor')).not.toBeNull(), { timeout: 10_000 })
    const view = EditorView.findFromDOM(container.querySelector<HTMLElement>('.cm-editor')!)!
    expect(view.state.doc.toString()).toBe('one\n')
    act(() => view.dispatch({ changes: { from: 0, insert: 'mine, ' } }))
    meanwhile?.()
    fireEvent.click(container.querySelector('[data-settings-project-id="two"]')!)
    await waitFor(() => expect(container.querySelector('.cm-editor')).toBeNull())
    await pause(300)
  }
  const draftOf = async (path: string): Promise<string | null> => (await getDraft(primaryScope().hostKey, path))?.text ?? null

  it.each([
    ['has a file of that name', true, 'two\n'],
    ['has its folder and no file', true, undefined],
    ['has neither', false, undefined],
  ])('the other workspace %s', async (_has, there, two) => {
    if (there) folders.add(folder(TWO))
    if (two !== undefined) disk.set(TWO, two)
    await typeThenChooseTwo()
    expect(disk.get(TWO)).toBe(two)
    expect(await draftOf(TWO)).toBeNull()
    expect(disk.get(ONE)).toBe('mine, one\n')
  }, 30_000)

  it('somebody saved the first file meanwhile: the words are its draft', async () => {
    folders.add(folder(TWO))
    disk.set(TWO, 'two\n')
    await typeThenChooseTwo(() => disk.set(ONE, 'theirs\n'))
    expect(disk.get(ONE)).toBe('theirs\n')
    expect(await draftOf(ONE)).toBe('mine, one\n')
    expect(disk.get(TWO)).toBe('two\n')
    expect(await draftOf(TWO)).toBeNull()
  }, 30_000)
})
