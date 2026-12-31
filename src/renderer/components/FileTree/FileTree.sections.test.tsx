// @vitest-environment jsdom
// The sections above the tree (Environment, AI files, shared files): what they ask the server when an agent is opened,
// and whose they show. The root is listed once, for the tree and for them.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { render, fireEvent, act, cleanup } from '@testing-library/react'

type Row = { name: string; path: string; isDirectory: boolean }
const h = vi.hoisted(() => ({
  fs: {} as Record<string, unknown>,
  asked: [] as string[],
  /** A folder whose listing waits until it is let go. */
  held: new Map<string, Promise<void>>(),
  fails: new Set<string>(),
  shared: new Map<string, Promise<unknown[]>>(),
  project: null as string | null,
  changed: null as null | ((e: { paths?: string[] }) => void),
}))
const file = (dir: string, name: string): Row => ({ name, path: `${dir}/${name}`, isDirectory: false })
const folder = (dir: string, name: string): Row => ({ name, path: `${dir}/${name}`, isDirectory: true })
/** Holds a folder's listing; the answer lets it go. */
function hold(dir: string): () => void {
  let go = (): void => undefined
  h.held.set(dir, new Promise((ok) => (go = () => { h.held.delete(dir); ok() })))
  return () => go()
}

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => Promise.resolve()) }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }))
vi.mock('@tauri-apps/api/webviewWindow', () => ({ getCurrentWebviewWindow: () => ({ listen: () => Promise.resolve(() => {}) }) }))
vi.mock('@/lib/daemon-cli', async (o) => ({
  ...(await o<object>()),
  daemonCliGet: vi.fn(async (_scope: unknown, route: string, q: { path: string }) => {
    if (route !== 'fs/read-dir') return {}
    h.asked.push(q.path)
    await h.held.get(q.path)
    if (h.fails.has(q.path)) throw new Error('no answer')
    return ((h.fs[q.path] ?? []) as Row[]).map((e) => ({ ...e, size: 1, modifiedAt: 1 }))
  }),
  daemonCliPost: vi.fn(async () => ({})),
}))
vi.mock('@/components/Room/RoomContext', () => {
  const room = {
    scope: { hostKey: 'far', label: 'Far' },
    tabs: { getState: () => ({ openFileAsTab: vi.fn(), openFileInNewTab: vi.fn() }) },
    activeProjectId: () => h.project,
    readOnly: false,
    localCommands: false,
  }
  return { useRoom: () => room, useRoomProjects: (sel: (p: unknown[]) => unknown) => sel([]) }
})
vi.mock('@/lib/local-only-actions', () => ({ isRemoteScope: () => true, mayRunLocalActions: () => false, roomMayRun: () => false }))
vi.mock('@/stores/session-events', () => ({
  onFsChanged: (_scope: unknown, fn: (e: { paths?: string[] }) => void) => { h.changed = fn; return () => { h.changed = null } },
  onWorkspaceResourcesChanged: () => () => {},
  onAppHello: () => () => {},
}))
vi.mock('@/components/Projects/projects-api', () => ({
  fetchWorkspaceResources: vi.fn((_scope: unknown, id: string) => h.shared.get(id) ?? Promise.resolve([])),
  addWorkspaceResource: vi.fn(),
  removeWorkspaceResource: vi.fn(),
}))
vi.mock('@/lib/seti-file-icons', () => ({ SetiFileIcon: () => null }))

import FileTree from './FileTree'
import { forgetFileTrees } from './treeMemory'
import { useFileTreeStore } from '@/stores/filetree'

const wait = (ms = 60): Promise<void> => act(() => new Promise<void>((r) => setTimeout(r, ms)))
const heading = (name: string): HTMLElement | null => [...document.querySelectorAll<HTMLElement>('button')].find((b) => b.textContent?.trim() === name) ?? null
const environment = (): HTMLElement | null => heading('Environment')
/** The files in the open section, by their text. */
const chips = (): string[] => [...(environment()?.parentElement?.querySelectorAll(':scope > div button') ?? [])].map((b) => b.textContent?.trim() ?? '')
const times = (dir: string): number => h.asked.filter((p) => p === dir).length
const under = (root: string): string[] => h.asked.filter((p) => p.startsWith(`${root}/`))

/** Ten folders, of which `env` have a .env of their own. */
function agent(root: string, over: { rootEnv?: boolean; env?: string[]; more?: Row[] } = {}): void {
  const names = Array.from({ length: 10 }, (_, i) => `dir-${i}`)
  h.fs[root] = [...names.map((n) => folder(root, n)), file(root, 'README.md'), ...(over.rootEnv ? [file(root, '.env')] : []), ...(over.more ?? [])]
  for (const n of names) h.fs[`${root}/${n}`] = [file(`${root}/${n}`, 'one.ts'), ...(over.env?.includes(n) ? [file(`${root}/${n}`, '.env.local')] : [])]
}

beforeEach(() => {
  forgetFileTrees()
  Object.assign(h, { fs: {}, asked: [], held: new Map(), fails: new Set(), shared: new Map(), project: null, changed: null })
  useFileTreeStore.setState({ searchQuery: '', showHiddenFiles: true })
})
afterEach(() => cleanup())

describe('the root has a .env of its own', () => {
  it('its listing is asked for once, the heading is there, and no folder is searched while the section is closed', async () => {
    agent('/a', { rootEnv: true, env: ['dir-3'], more: [file('/a', 'CLAUDE.md')] })
    render(<FileTree rootPath="/a" />)
    await wait()
    expect(environment()).not.toBeNull()
    expect(heading('AI Config')).not.toBeNull()
    expect([times('/a'), under('/a')]).toEqual([1, []])
  })

  it('opened, the section searches the folders and shows their files too', async () => {
    agent('/a', { rootEnv: true, env: ['dir-3'] })
    render(<FileTree rootPath="/a" />)
    await wait()
    fireEvent.click(environment()!)
    await wait()
    expect(chips().join(' ')).toContain('.env')
    expect(chips()).toHaveLength(2)
    expect([times('/a'), new Set(under('/a')).size]).toEqual([1, 10])
  })

  it('left open for one agent, it is searched at once for the next', async () => {
    agent('/a', { rootEnv: true })
    agent('/b', { rootEnv: true, env: ['dir-7'] })
    const { rerender } = render(<FileTree rootPath="/a" />)
    await wait()
    fireEvent.click(environment()!)
    await wait()
    rerender(<FileTree rootPath="/b" />)
    await wait()
    expect(chips()).toHaveLength(2)
  })

  it('its last .env is deleted while the section is closed: the folders are searched, and theirs keeps the heading', async () => {
    agent('/a', { rootEnv: true, env: ['dir-3'] })
    render(<FileTree rootPath="/a" />)
    await wait()
    h.fs['/a'] = (h.fs['/a'] as Row[]).filter((e) => e.name !== '.env')
    act(() => h.changed?.({ paths: ['/a/.env'] }))
    await wait(450)
    expect(environment()).not.toBeNull()
    fireEvent.click(environment()!)
    await wait()
    expect(chips()).toHaveLength(1)
  })
})

describe('the root has none', () => {
  it('the folders are searched after the tree is there, and one of theirs brings the heading', async () => {
    agent('/a', { env: ['dir-8'] })
    const go = hold('/a')
    render(<FileTree rootPath="/a" />)
    await wait()
    expect(under('/a')).toEqual([])
    act(go)
    await wait()
    expect(document.body.textContent).toContain('dir-0')
    expect(environment()).not.toBeNull()
    expect(times('/a')).toBe(1)
  })

  it('back at an agent whose folders were searched to the end, nothing is asked again', async () => {
    agent('/a', { env: ['dir-8'] })
    agent('/b')
    const { rerender } = render(<FileTree rootPath="/a" />)
    await wait()
    rerender(<FileTree rootPath="/b" />)
    await wait()
    h.asked.length = 0
    rerender(<FileTree rootPath="/a" />)
    await wait()
    expect([environment() !== null, h.asked]).toEqual([true, []])
  })

  it('a folder that gave no answer: the search counts as not finished, and runs again on coming back', async () => {
    agent('/a', { env: ['dir-8'] })
    agent('/b')
    h.fails.add('/a/dir-8')
    const { rerender } = render(<FileTree rootPath="/a" />)
    await wait()
    expect(environment()).toBeNull()
    rerender(<FileTree rootPath="/b" />)
    await wait()
    h.fails.clear()
    rerender(<FileTree rootPath="/a" />)
    await wait()
    expect(environment()).not.toBeNull()
  })
})

describe('another agent is opened meanwhile', () => {
  it('the search of the one before ends, and its files never stand at the new one', async () => {
    agent('/a', { env: ['dir-2', 'dir-5'] })
    agent('/b')
    const go = hold('/a/dir-2')
    const { rerender } = render(<FileTree rootPath="/a" />)
    await wait()
    rerender(<FileTree rootPath="/b" />)
    await wait()
    act(go)
    await wait()
    expect(environment()).toBeNull()
    expect(under('/a').filter((p) => p > '/a/dir-2')).toEqual([])
  })

  it('the section is closed for good with the drawer: its search ends', async () => {
    agent('/a')
    const go = hold('/a/dir-2')
    const { unmount } = render(<FileTree rootPath="/a" />)
    await wait()
    unmount()
    go()
    await wait()
    expect(under('/a').filter((p) => p > '/a/dir-2')).toEqual([])
  })

  it('shared files that come late are not shown for the new one', async () => {
    agent('/a')
    agent('/b')
    let come = (_: unknown[]): void => undefined
    h.shared.set('pa', new Promise((ok) => (come = ok)))
    h.shared.set('pb', Promise.resolve([]))
    h.project = 'pa'
    const { rerender } = render(<FileTree rootPath="/a" />)
    await wait()
    h.project = 'pb'
    rerender(<FileTree rootPath="/b" />)
    await wait()
    await act(async () => come([{ filePath: '/a/plan-of-a.md', fileName: 'plan-of-a.md', missing: false }]))
    await wait()
    const open = [...document.querySelectorAll<HTMLElement>('button')].find((b) => b.textContent?.startsWith('Workspace Resources'))
    expect(open).toBeDefined()
    fireEvent.click(open!)
    expect(document.body.textContent).not.toContain('plan-of-a.md')
    expect(open!.textContent).not.toMatch(/\d/)
  })
})
