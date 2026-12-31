// @vitest-environment jsdom
// A sign-in builds the tabs of the window anew. A text that wasn't saved is kept and offered then, and only a press
// saves it. Closing a tab for another workspace saves as ever.

import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react'

const disk = vi.hoisted(() => ({ files: new Map<string, string>(), writes: [] as Array<{ path: string; content: string }>, hold: null as Promise<void> | null }))
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(async (_s: unknown, route: string, q: { path: string }) => {
    if (route === 'fs/read-file') return { path: q.path, content: disk.files.get(q.path) }
    throw new Error(`unexpected GET ${route}`)
  }),
  // The server's check: it writes only over the text the edit began from.
  daemonCliPost: vi.fn(async (_s: unknown, route: string, body: { path: string; content: string; expect: string }) => {
    if (route !== 'fs/write-file') return { success: true }
    if (disk.hold) await disk.hold
    const now = disk.files.get(body.path) ?? ''
    if (body.expect !== (await sha256Hex(now))) throw new DaemonHttpError('conflict', 409, 'file_changed', null, { code: 'file_changed', current: { sha256: await sha256Hex(now), content: now } })
    disk.files.set(body.path, body.content)
    disk.writes.push({ path: body.path, content: body.content })
    return { success: true }
  }),
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
// CodeMirror doesn't type in jsdom: a textarea stands in.
vi.mock('./CodeEditor', () => ({
  getLanguageName: () => 'Plain Text',
  CodeEditor: (p: { code: string; onChange?: (c: string) => void; onSave?: (c: string) => void }) => (
    <textarea data-testid="ed" value={p.code} onChange={(e) => p.onChange?.(e.target.value)} onKeyDown={(e) => e.key === 'S' && p.onSave?.(p.code)} />
  ),
}))

import { DaemonHttpError } from '@/lib/daemon-http-error'
import { setEditorPreview } from '@/lib/editor/preview-switch'
import { resetDraftsForTests } from '@/lib/editor/save-model/drafts'
import { sha256Hex } from '@/lib/editor/save-model/write'
import { noteLogin, sessionOf } from '@/lib/login-id'
import { primaryScope } from '@/kessel/server-scope'
import { __resetConnectHostStoreForTests, useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { useToastStore } from '@/stores/toast'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { FileViewerPane } from './FileViewerPane'

const ENTRY = { id: 'g', label: 'Garden', hostname: 'garden.example', port: 443, secure: true, username: 'ana', token: '', remember: false, lastConnectedAt: null } as ConnectHost
const [A, B] = ['/ws/notes.txt', '/ws/long.txt']
const store = () => useConnectHostStore.getState()
const wait = (ms: number): Promise<void> => act(async () => void (await new Promise((r) => setTimeout(r, ms))))
let turn = 0

/** `name` is signed in, and the server says so. */
function signIn(name: string, opts: { signIn?: true; silent?: true } = { signIn: true }): void {
  act(() => {
    store().setHostToken('g', `${name}-${++turn}`, { ...opts, username: name })
    noteLogin(sessionOf(primaryScope()), primaryScope().connectHost(), { id: `id-${name}`, username: name })
  })
}
const open = (path: string): { unmount: () => void } => renderInPrimaryRoom(<FileViewerPane filePath={path} paneId={path} tabId={path} />)
const editor = async (): Promise<HTMLTextAreaElement> => (await screen.findByTestId('ed')) as HTMLTextAreaElement
/** `path` open with `text` typed and not saved. */
async function typed(path: string, text: string): Promise<{ unmount: () => void }> {
  const view = open(path)
  const at = await editor()
  await waitFor(() => expect(at.value).toBe(disk.files.get(path)))
  fireEvent.change(at, { target: { value: text } })
  return view
}
const press = async (name: string): Promise<void> => void fireEvent.click(await screen.findByRole('button', { name }))
const save = async (): Promise<void> => void fireEvent.keyDown(await editor(), { key: 'S' })

beforeEach(() => {
  globalThis.indexedDB = new IDBFactory()
  resetDraftsForTests()
  localStorage.clear()
  Object.assign(disk, { files: new Map([[A, 'one\n'], [B, 'two\n']]), writes: [], hold: null })
  useToastStore.setState({ toasts: [] })
  vi.stubGlobal('fetch', vi.fn(async () => new Response('{}', { status: 500 })))
  useConnectHostStore.setState({ hosts: [ENTRY], activeHost: ENTRY, restrictedHosts: [], recovery: { kind: 'connected' }, sessionEpoch: 0 })
  signIn('ana')
})
afterEach(() => {
  cleanup()
  __resetConnectHostStoreForTests()
  vi.unstubAllGlobals()
})

it('after a sign-in both texts are kept and offered; shown and saved, each is written once', async () => {
  const one = await typed(A, 'one\nmine\n')
  act(() => store().expireSession('g'))
  signIn('ana')
  one.unmount()
  const two = await typed(B, 'two\nmine\n')
  act(() => store().expireSession('g'))
  signIn('ana')
  two.unmount()
  await wait(60)
  expect(disk.writes).toEqual([])
  for (const [path, text] of [[A, 'one\nmine\n'], [B, 'two\nmine\n']] as const) {
    const view = open(path)
    await screen.findByText('You have text here that was never saved.')
    expect((await editor()).value).toBe(disk.files.get(path))
    await press('Show it')
    await waitFor(async () => expect((await editor()).value).toBe(text))
    expect(disk.writes.filter((w) => w.path === path)).toEqual([])
    await save()
    await waitFor(() => expect(disk.writes.filter((w) => w.path === path)).toEqual([{ path, content: text }]))
    await wait(40)
    view.unmount()
  }
  await wait(40)
  expect(disk.writes).toHaveLength(2)
})

it('a tab that closes for another workspace is saved; so is one after a login was renewed by itself', async () => {
  const one = await typed(A, 'one\nmine\n')
  one.unmount()
  await waitFor(() => expect(disk.files.get(A)).toBe('one\nmine\n'))
  const two = await typed(B, 'two\nmine\n')
  signIn('ana', { silent: true })
  two.unmount()
  await waitFor(() => expect(disk.files.get(B)).toBe('two\nmine\n'))
  expect(useToastStore.getState().toasts).toEqual([])
})

it('the file has changed on the disk meanwhile: that stays, and the text is offered with it', async () => {
  const view = await typed(A, 'one\nmine\n')
  act(() => store().expireSession('g'))
  disk.files.set(A, 'zero\none\n')
  signIn('ana')
  view.unmount()
  await wait(60)
  expect([disk.writes, disk.files.get(A)]).toEqual([[], 'zero\none\n'])
  open(A)
  await press('Show it')
  await waitFor(async () => expect((await editor()).value).toBe('zero\none\nmine\n'))
})

it('a save under way when the session ends lands or not: nothing is written twice, and nothing is offered that the file has', async () => {
  let land!: () => void
  disk.hold = new Promise<void>((r) => (land = r))
  const view = await typed(A, 'one\nmine\n')
  await save()
  await wait(20)
  act(() => store().expireSession('g'))
  signIn('ana')
  view.unmount()
  land()
  disk.hold = null
  await waitFor(() => expect(disk.writes).toEqual([{ path: A, content: 'one\nmine\n' }]))
  await wait(60)
  expect(useToastStore.getState().toasts).toEqual([])
  open(A)
  await waitFor(async () => expect((await editor()).value).toBe('one\nmine\n'))
  await wait(60)
  expect(screen.queryByText('You have text here that was never saved.')).toBeNull()
  expect(disk.writes).toHaveLength(1)
})

it('the new editor brings the text back by itself, and writes it once the person types on', async () => {
  setEditorPreview('code', true)
  const view = await typed(A, 'one\nmine\n')
  act(() => store().expireSession('g'))
  signIn('ana')
  view.unmount()
  open(A)
  await screen.findByText(/Your unsaved changes are back/)
  await waitFor(async () => expect((await editor()).value).toBe('one\nmine\n'))
  await wait(1_200)
  expect(disk.writes).toEqual([])
  fireEvent.change(await editor(), { target: { value: 'one\nmine\nmore\n' } })
  await waitFor(() => expect(disk.writes).toEqual([{ path: A, content: 'one\nmine\nmore\n' }]), { timeout: 3_000 })
})
