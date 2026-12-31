// @vitest-environment jsdom

// The multiplayer switches' hook, shared by Settings and the + panel: it reads
// the cores for the scope it is given, reads again on `doc_cores_changed`,
// asks before turning off while files are open live, flips several cores in
// one write, and keeps what the write did.

import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from '@testing-library/react'

type Json = Record<string, unknown>

const h = vi.hoisted(() => ({
  cores: null as unknown,
  gets: [] as string[],
  posts: [] as Array<{ route: string; body: unknown; server?: string }>,
  postError: null as Error | null,
  report: null as unknown,
  /** Set: each read waits here, with the server it went to. */
  waiting: null as null | Array<{ server: string; answer: (v: unknown) => void; fail: (e: Error) => void }>,
}))

const events = vi.hoisted(() => ({ handlers: new Set<(e: unknown) => void>() }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

vi.mock('@/lib/daemon-cli', async (orig) => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    ...(await orig<typeof import('@/lib/daemon-cli')>()),
    daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
      h.gets.push(route)
      if (h.waiting) return new Promise((answer, fail) => h.waiting!.push({ server: primaryScope().connectionKey, answer, fail }))
      return h.cores
    }),
    daemonCliPost: primaryOnly(async (route: string, body: unknown) => {
      h.posts.push({ route, body, server: primaryScope().connectionKey })
      if (h.postError) throw h.postError
      return h.report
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
import { homeHostKey } from '@/lib/host-key'
import { primaryScope, scopeForHost } from '@/kessel/server-scope'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { useConnectHostStore, type ActiveHost } from '@/stores/connect-host'
import { ActionNote } from './ActionNote'
import { turnOffMessage } from './multiplayer-cores-api'
import { coreFlipLines, groupOn, useDocCoreSwitches, useFlipNote, type DocCoreSwitches, type FlipResult } from './useDocCoreSwitches'
import { appGroups } from './multiplayer-apps'

function core(id: string, over: Json = {}): Json {
  return {
    id,
    name: `${id} core`,
    status: 'beta',
    description: `${id} description.`,
    view: 'none',
    on: false,
    open: { files: 0, participants: 0, paths: [] },
    lastChange: null,
    ...over,
  }
}

function answer(cores: Json[], over: Json = {}): Json {
  return { ok: true, canChange: true, later: [], cores, ...over }
}

async function mountHook(): Promise<{ current: DocCoreSwitches }> {
  const view = renderHook(() => useDocCoreSwitches(primaryScope()))
  await waitFor(() => expect(view.result.current.data).not.toBeNull())
  return view.result
}

beforeEach(() => {
  h.cores = answer([core('markdown', { view: 'live' })])
  h.gets = []
  h.posts = []
  h.postError = null
  h.report = { multiplayerCoresReport: { changed: [], closed: 0, written: 0, failed: [], paths: [] } }
  events.handlers.clear()
  h.waiting = null
  useConnectHostStore.setState({ activeHost: 'local', hosts: [], sessionEpoch: 0 })
})

afterEach(() => {
  cleanup()
})

describe('useDocCoreSwitches', () => {
  it('reads the cores for the scope it is given', async () => {
    const r = await mountHook()
    expect(h.gets).toEqual(['docs/cores'])
    expect(r.current.data?.cores.map((c) => c.id)).toEqual(['markdown'])
    expect(r.current.loadError).toBeNull()
  })

  it('guard: switched off (a server without the cores) it reads nothing and listens to nothing', async () => {
    const view = renderHook(() => useDocCoreSwitches(primaryScope(), { enabled: false }))
    await act(async () => {})
    expect(h.gets).toEqual([])
    expect(events.handlers.size).toBe(0)
    expect(view.result.current.data).toBeNull()
  })

  it('reads each core’s file types leniently: a row it can’t read is left out, no list is null', async () => {
    h.cores = answer([core('text', { types: [{ id: 'plain', name: 'Plain', extensions: ['txt'], on: true }, { id: 7 }, { id: 'tables', on: 'yes' }] }), core('markdown')])
    const r = await mountHook()
    expect(r.current.data?.cores.map((c) => c.types)).toEqual([[{ id: 'plain', name: 'Plain', extensions: ['txt'], on: true }], null])
  })

  it('reads again on doc_cores_changed', async () => {
    const r = await mountHook()
    h.cores = answer([core('markdown', { view: 'live', on: true })])
    act(() => {
      for (const fn of events.handlers) fn({ kind: 'doc_cores_changed' })
    })
    await waitFor(() => expect(r.current.data?.cores[0].on).toBe(true))
    expect(h.gets).toEqual(['docs/cores', 'docs/cores'])
  })

  it('guard: asks before turning off while files are open; Cancel writes nothing', async () => {
    h.cores = answer([core('markdown', { view: 'live', on: true, open: { files: 1, participants: 1, paths: ['a.md'] } })])
    render(<ConfirmDialog />)
    const r = await mountHook()
    let out: Promise<FlipResult> | null = null
    act(() => {
      out = r.current.flip(r.current.data!.cores[0])
    })
    await waitFor(() => expect(screen.getByText('Turn off multiplayer for Markdown files?')).toBeTruthy())
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
    await expect(out!).resolves.toEqual({ ok: false, cancelled: true })
    expect(h.posts).toEqual([])
  })

  it("guard: a Member's refusal comes back as the flip's error and shows as the note", async () => {
    h.postError = new DaemonHttpError('updating "multiplayerCores" requires the Owner or Admin role', 403, null)
    function Harness(): React.JSX.Element {
      const s = useDocCoreSwitches(primaryScope())
      const { note, run } = useFlipNote()
      const c = s.data?.cores[0]
      return (
        <>
          {c ? (
            <button type="button" onClick={() => void run(() => s.flip(c), coreFlipLines(c).ok, coreFlipLines(c).fail)}>
              flip
            </button>
          ) : null}
          <ActionNote note={note} />
        </>
      )
    }
    render(<Harness />)
    fireEvent.click(await screen.findByRole('button', { name: 'flip' }))
    const alert = await screen.findByRole('alert')
    expect(alert.textContent).toBe(
      'Couldn’t turn on multiplayer for Markdown files. It’s still off.The server said: updating "multiplayerCores" requires the Owner or Admin role.',
    )
  })

  it('guard: a grouped flip is one write with every core, on only when all are on', async () => {
    h.cores = answer([core('cad', { on: true }), core('blend', { on: false }), core('fab', { on: true })])
    const r = await mountHook()
    const group = r.current.data!.cores
    expect(groupOn(group)).toBe(false)
    await act(async () => {
      await r.current.flipGroup(['cad', 'blend', 'fab'], 'CAD and 3D files')
    })
    // Not all on, so the click turns them all on, in one write.
    expect(h.posts).toMatchObject([{ route: 'settings/update', body: { multiplayerCores: { cad: true, blend: true, fab: true } } }])
    expect(groupOn([group[0], group[2]])).toBe(true)
  })

  it('guard: turning a group off asks once, naming the open files of all of them', async () => {
    h.cores = answer([
      core('cad', { on: true, open: { files: 1, participants: 1, paths: ['plan.dxf'] } }),
      core('blend', { on: true, open: { files: 2, participants: 1, paths: ['a.blend', 'b.blend'] } }),
      core('fab', { on: true, open: { files: 1, participants: 2, paths: ['board.gbr'] } }),
    ])
    render(<ConfirmDialog />)
    const r = await mountHook()
    let out: Promise<FlipResult> | null = null
    act(() => {
      out = r.current.flipGroup(['cad', 'blend', 'fab'], 'CAD and 3D files')
    })
    await waitFor(() => expect(screen.getByText('Turn off multiplayer for CAD and 3D files?')).toBeTruthy())
    const message = turnOffMessage({ files: 4, participants: 4, paths: ['plan.dxf', 'a.blend', 'b.blend', 'board.gbr'] })
    expect(message).toContain('4 files are open live (plan.dxf, a.blend, b.blend, board.gbr)')
    expect(screen.getByText(message)).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Turn off' }))
    await act(async () => {
      await out
    })
    expect(h.posts).toMatchObject([{ route: 'settings/update', body: { multiplayerCores: { cad: false, blend: false, fab: false } } }])
  })

  it('guard: keeps what the write did from the answer', async () => {
    h.report = {
      multiplayerCores: { markdown: false },
      multiplayerCoresReport: {
        changed: [{ core: 'markdown', on: false }],
        closed: 2,
        written: 1,
        failed: [{ path: 'b.md', error: 'disk full' }],
        paths: ['a.md', 'b.md'],
      },
    }
    h.cores = answer([core('markdown', { view: 'live', on: true })])
    const r = await mountHook()
    let out: FlipResult | null = null
    await act(async () => {
      out = await r.current.flip(r.current.data!.cores[0])
    })
    expect(out).toEqual({
      ok: true,
      report: {
        changed: [{ core: 'markdown', on: false }],
        closed: 2,
        written: 1,
        failed: [{ path: 'b.md', error: 'disk full' }],
        paths: ['a.md', 'b.md'],
      },
    })
  })
})

describe('guard: the window switches servers (its scope is one object that changes in place)', () => {
  const host = (id: string): ActiveHost => ({ id, label: id, hostname: '127.0.0.1', port: id.charCodeAt(0) - 96, token: '' }) as unknown as ActiveHost
  const go = (to: ActiveHost): void => act(() => useConnectHostStore.setState({ activeHost: to }))
  const ids = (r: { current: DocCoreSwitches }): string[] | null => r.current.data?.cores.map((c) => c.id) ?? null
  const settle = async (run: () => void): Promise<void> => act(async () => run())
  const open = { files: 1, participants: 1, paths: ['a.md'] }

  it('nothing of the first server shows on the second, from the first moment; then its own cores do', async () => {
    h.cores = answer([core('markdown', { open })], { canChange: true })
    const r = await mountHook()
    h.waiting = []
    go(host('b'))
    expect([r.current.data, r.current.loadError]).toEqual([null, null])
    expect(h.waiting).toHaveLength(1)
    await settle(() => h.waiting![0].answer(answer([core('text')], { canChange: false })))
    expect([ids(r), r.current.data?.canChange]).toEqual([['text'], false])
  })

  it('switched while a read is on its way, the answers in the wrong order: the shown server’s stays', async () => {
    h.waiting = []
    const { result: r } = renderHook(() => useDocCoreSwitches(primaryScope()))
    go(host('b'))
    expect(h.waiting.map((w) => w.server)).toHaveLength(2)
    await settle(() => h.waiting![1].answer(answer([core('text')])))
    expect(ids(r)).toEqual(['text'])
    await settle(() => h.waiting![0].answer(answer([core('markdown')])))
    expect(ids(r)).toEqual(['text'])
    // A late failure of the first says nothing about the second either.
    go(host('c'))
    go(host('b'))
    await settle(() => h.waiting![3].answer(answer([core('text')])))
    await settle(() => h.waiting![2].fail(new Error('c is down')))
    expect([ids(r), r.current.loadError]).toEqual([['text'], null])
  })

  it('two reads of one server: the older answer never replaces the newer', async () => {
    h.waiting = []
    const { result: r } = renderHook(() => useDocCoreSwitches(primaryScope()))
    act(() => void r.current.load())
    await settle(() => h.waiting![1].answer(answer([core('markdown', { on: true })])))
    await settle(() => h.waiting![0].answer(answer([core('markdown', { on: false })])))
    expect(r.current.data?.cores[0].on).toBe(true)
  })

  it('the second server can’t be read: its error shows, not the first one’s cores; a failed refresh keeps its own', async () => {
    const r = await mountHook()
    h.waiting = []
    go(host('b'))
    await settle(() => h.waiting![0].fail(new Error('down')))
    expect([r.current.data, (r.current.loadError as Error).message]).toEqual([null, 'down'])
    act(() => r.current.retry())
    await settle(() => h.waiting![1].answer(answer([core('text')])))
    expect([ids(r), r.current.loadError]).toEqual([['text'], null])
    act(() => void r.current.load())
    await settle(() => h.waiting![2].fail(new Error('down again')))
    expect([ids(r), (r.current.loadError as Error).message]).toEqual([['text'], 'down again'])
  })

  it('switched off, it shows nothing, and an answer still on its way changes nothing', async () => {
    h.waiting = []
    const view = renderHook(({ enabled }) => useDocCoreSwitches(primaryScope(), { enabled }), { initialProps: { enabled: true } })
    await settle(() => h.waiting![0].answer(answer([core('markdown')])))
    act(() => void view.result.current.load())
    view.rerender({ enabled: false })
    expect(view.result.current.data).toBeNull()
    await settle(() => h.waiting![1].answer(answer([core('text')])))
    expect(view.result.current.data).toBeNull()
  })

  it('a "Turn off?" asked about the first server writes nothing to the second', async () => {
    h.cores = answer([core('markdown', { view: 'live', on: true, open })])
    render(<ConfirmDialog />)
    const r = await mountHook()
    let out: Promise<FlipResult> | null = null
    act(() => {
      out = r.current.flip(r.current.data!.cores[0])
    })
    await waitFor(() => expect(screen.getByRole('button', { name: 'Turn off' })).toBeTruthy())
    go(host('b'))
    // It isn't there to be pressed any more: its answer is Cancel (stores/confirm-dialog.ts).
    expect(screen.queryByRole('button', { name: 'Turn off' })).toBeNull()
    await expect(out!).resolves.toEqual({ ok: false, cancelled: true })
    expect(h.posts).toEqual([])
  })

  it('and if its answer were a Yes all the same, nothing is written either: the page checks for itself', async () => {
    h.cores = answer([core('markdown', { view: 'live', on: true, open })])
    const r = await mountHook()
    const real = useConfirmDialogStore.getState().confirm
    let yes = (): void => {}
    useConfirmDialogStore.setState({ confirm: () => new Promise((done) => (yes = () => done(true))) })
    try {
      let out: Promise<FlipResult> | null = null
      act(() => {
        out = r.current.flip(r.current.data!.cores[0])
      })
      go(host('b'))
      yes()
      await expect(out!).resolves.toEqual({ ok: false, cancelled: true })
      expect(h.posts).toEqual([])
    } finally {
      useConfirmDialogStore.setState({ confirm: real })
    }
  })

  it('a write still running on the first server doesn’t hold the second one’s switches', async () => {
    const r = await mountHook()
    let land = (): void => {}
    act(() => void r.current.write('save-immediately', () => new Promise<void>((y) => (land = y))))
    expect(r.current.busy).toBe('save-immediately')
    go(host('b'))
    expect(r.current.busy).toBeNull()
    await settle(() => land())
    expect(r.current.busy).toBeNull()
  })

  const signedIn = (username: string, token: string, id = 'b'): ActiveHost => ({ ...(host(id) as object), username, token }) as unknown as ActiveHost
  const canChange = (r: { current: DocCoreSwitches }): boolean | null => r.current.data?.canChange ?? null

  it('another person signs in on the same server: what the last one could change is gone at once, then theirs shows', async () => {
    act(() => useConnectHostStore.setState({ activeHost: signedIn('ana', 't1') }))
    h.cores = answer([core('markdown')], { canChange: true })
    const r = await mountHook()
    expect(canChange(r)).toBe(true)
    h.waiting = []
    go(signedIn('ben', 't2'))
    expect(r.current.data).toBeNull()
    await settle(() => h.waiting![0].answer(answer([core('markdown')], { canChange: false })))
    expect(canChange(r)).toBe(false)
  })

  it('signed out, then someone else signs in, with the first one’s read still on its way: it is dropped', async () => {
    act(() => useConnectHostStore.setState({ activeHost: signedIn('ana', 't1') }))
    h.waiting = []
    const { result: r } = renderHook(() => useDocCoreSwitches(primaryScope()))
    go(signedIn('ana', ''))
    go(signedIn('ben', 't2'))
    expect(h.waiting.length).toBeGreaterThan(1)
    await settle(() => h.waiting!.at(-1)!.answer(answer([core('markdown')], { canChange: false })))
    await settle(() => h.waiting![0].answer(answer([core('markdown')], { canChange: true })))
    expect(canChange(r)).toBe(false)
  })

  it('the same person signs in again (a new role counts): read again; a refreshed token isn’t a new login', async () => {
    act(() => useConnectHostStore.setState({ activeHost: signedIn('ana', 't1'), sessionEpoch: 4 }))
    const r = await mountHook()
    const before = h.gets.length
    go(signedIn('ana', 't1-refreshed'))
    expect([h.gets.length, r.current.data === null]).toEqual([before, false])
    h.waiting = []
    act(() => useConnectHostStore.setState({ activeHost: signedIn('ana', 't2'), sessionEpoch: 5 }))
    expect([h.gets.length, r.current.data]).toEqual([before + 1, null])
  })

  it('a login saved without a name, its token refreshed: simply read again, with no error', async () => {
    act(() => useConnectHostStore.setState({ activeHost: signedIn('', 't1') }))
    const r = await mountHook()
    h.waiting = []
    go(signedIn('', 't1-refreshed'))
    expect([h.waiting.length, r.current.loadError]).toEqual([1, null])
    await settle(() => h.waiting![0].answer(answer([core('text')])))
    expect([ids(r), r.current.loadError]).toEqual([['text'], null])
  })

  it('a pinned server follows its own login, not the window’s', async () => {
    const pinned = (username: string, token: string): unknown[] => [{ ...(signedIn(username, token, 'c') as object) }]
    act(() => useConnectHostStore.setState({ hosts: pinned('ana', 't1') as never }))
    const key = homeHostKey(host('c') as never)
    h.cores = answer([core('markdown')])
    const { result: r } = renderHook(() => useDocCoreSwitches(scopeForHost(key)))
    await waitFor(() => expect(r.current.data).not.toBeNull())
    const before = h.gets.length
    go(host('b'))
    expect([h.gets.length, r.current.data === null]).toEqual([before, false])
    h.waiting = []
    act(() => useConnectHostStore.setState({ hosts: pinned('ben', 't2') as never }))
    expect([h.gets.length, r.current.data]).toEqual([before + 1, null])
  })

  for (const next of ['another server', 'another person'] as const)
    it(`guard: the page's switch for a kind of file: a "Turn off?" asked before ${next} writes nothing after`, async () => {
      act(() => useConnectHostStore.setState({ activeHost: signedIn('ana', 't1') }))
      h.cores = answer([core('text', { view: 'live', on: true, open, types: [{ id: 'plain', name: 'Plain text', extensions: ['txt'], on: true, open }, { id: 'code', name: 'Code', extensions: ['ts'], on: true }] })])
      render(<ConfirmDialog />)
      const r = await mountHook()
      const [app] = appGroups(r.current.data!)[0].apps
      let out: Promise<FlipResult> | null = null
      act(() => {
        out = r.current.setParts(app, [app.parts[0]], false, 'k')
      })
      await waitFor(() => expect(screen.getByRole('button', { name: 'Turn off' })).toBeTruthy())
      go(next === 'another server' ? host('c') : signedIn('ben', 't2'))
      // It closes by itself; an answer can't be given for the next one.
      await waitFor(() => expect(screen.queryByRole('button', { name: 'Turn off' })).toBeNull())
      await expect(out!).resolves.toEqual({ ok: false, cancelled: true })
      expect(h.posts).toEqual([])
    })

  for (const next of ['another server', 'another person'] as const)
    it(`guard: an app whose kinds are some on, some off: its "which way?" asked before ${next} writes nothing, is busy while open, and closes by itself`, async () => {
      act(() => useConnectHostStore.setState({ activeHost: signedIn('ana', 't1') }))
      h.cores = answer([core('text', { view: 'live', on: true, types: [{ id: 'plain', name: 'Plain text', extensions: ['txt'], on: true }, { id: 'code', name: 'Code', extensions: ['ts'], on: false }] })])
      render(<ConfirmDialog />)
      const r = await mountHook()
      const [app] = appGroups(r.current.data!)[0].apps
      let out: Promise<FlipResult> | null = null
      act(() => {
        out = r.current.setParts(app, app.parts, 'ask', 'k')
      })
      await waitFor(() => expect(screen.getByRole('button', { name: 'Turn all on' })).toBeTruthy())
      // While it is open the page is busy: no second switch starts.
      expect(r.current.busy).toBe('k')
      await expect(r.current.setParts(app, [app.parts[1]], true, 'k2')).resolves.toEqual({ ok: false, cancelled: true })
      go(next === 'another server' ? host('c') : signedIn('ben', 't2'))
      // The question is gone with the login or server it was asked for.
      await waitFor(() => expect(screen.queryByRole('button', { name: 'Turn all on' })).toBeNull())
      await expect(out!).resolves.toEqual({ ok: false, cancelled: true })
      expect(h.posts).toEqual([])
    })

  it('guard: "which way?" answered for the same login and server: one write, and the note knows which way', async () => {
    act(() => useConnectHostStore.setState({ activeHost: signedIn('ana', 't1') }))
    h.cores = answer([core('text', { view: 'live', on: true, types: [{ id: 'plain', name: 'Plain text', extensions: ['txt'], on: true }, { id: 'code', name: 'Code', extensions: ['ts'], on: false }] })])
    render(<ConfirmDialog />)
    const r = await mountHook()
    const [app] = appGroups(r.current.data!)[0].apps
    let out: Promise<FlipResult> | null = null
    act(() => {
      out = r.current.setParts(app, app.parts, 'ask', 'k')
    })
    fireEvent.click(await screen.findByRole('button', { name: 'Turn all on' }))
    await expect(out!).resolves.toMatchObject({ ok: true, on: true })
    expect(h.posts).toHaveLength(1)
  })

  it('a "Turn off?" asked of one person writes nothing as the next', async () => {
    act(() => useConnectHostStore.setState({ activeHost: signedIn('ana', 't1') }))
    h.cores = answer([core('markdown', { view: 'live', on: true, open })])
    render(<ConfirmDialog />)
    const r = await mountHook()
    let out: Promise<FlipResult> | null = null
    act(() => {
      out = r.current.flip(r.current.data!.cores[0])
    })
    await waitFor(() => expect(screen.getByRole('button', { name: 'Turn off' })).toBeTruthy())
    go(signedIn('ben', 't2'))
    fireEvent.click(screen.getByRole('button', { name: 'Turn off' }))
    await expect(out!).resolves.toEqual({ ok: false, cancelled: true })
    expect(h.posts).toEqual([])
  })

  it('guard: a sign-in announced on its own (before the saved login changes) is heard too', async () => {
    const saved = signedIn('ana', 't1', 'c')
    act(() => useConnectHostStore.setState({ hosts: [saved] as never }))
    const scope = scopeForHost(homeHostKey(saved as never))
    const view = renderHook(() => useDocCoreSwitches(scope))
    await waitFor(() => expect(view.result.current.data).not.toBeNull())
    const before = h.gets.length
    const { fireHostTokenSet } = await import('@/lib/connect-host-hooks')
    act(() => fireHostTokenSet({ hostKey: scope.hostKey, token: 't2', silent: false, username: '', prevUsername: '' }))
    expect(h.gets.length).toBe(before + 1)
  })

  it('guard: a pinned server: the same person signing in again by hand: read again at once', async () => {
    const saved = signedIn('ana', 't1', 'c')
    act(() => useConnectHostStore.setState({ hosts: [saved] as never }))
    const scope = scopeForHost(homeHostKey(saved as never))
    const view = renderHook(() => useDocCoreSwitches(scope))
    await waitFor(() => expect(view.result.current.data).not.toBeNull())
    const before = h.gets.length
    act(() => useConnectHostStore.getState().setHostToken('c', 't2'))
    expect(h.gets.length).toBe(before + 1)
  })

  it('guard: a pinned server: the same person signing in again while "Turn off?" is open writes nothing', async () => {
    const saved = signedIn('ana', 't1', 'c')
    act(() => useConnectHostStore.setState({ hosts: [saved] as never }))
    const scope = scopeForHost(homeHostKey(saved as never))
    h.cores = answer([core('markdown', { view: 'live', on: true, open })])
    render(<ConfirmDialog />)
    const view = renderHook(() => useDocCoreSwitches(scope))
    await waitFor(() => expect(view.result.current.data).not.toBeNull())
    let out: Promise<FlipResult> | null = null
    act(() => {
      out = view.result.current.flip(view.result.current.data!.cores[0])
    })
    await waitFor(() => expect(screen.getByRole('button', { name: 'Turn off' })).toBeTruthy())
    // Their own new sign-in there (not the automatic one): the name is the same.
    act(() => useConnectHostStore.getState().setHostToken('c', 't2'))
    fireEvent.click(screen.getByRole('button', { name: 'Turn off' }))
    await expect(out!).resolves.toEqual({ ok: false, cancelled: true })
    expect(h.posts).toEqual([])
  })

  it('away and back before the other answered: the old read isn’t brought back, and a failed one says so', async () => {
    const r = await mountHook()
    h.waiting = []
    go(host('b'))
    go('local')
    expect(r.current.data).toBeNull()
    await settle(() => h.waiting!.at(-1)!.fail(new Error('down')))
    expect([r.current.data, (r.current.loadError as Error).message]).toEqual([null, 'down'])
  })

  it('switched off and on again: read afresh, not brought back', async () => {
    h.waiting = []
    const view = renderHook(({ enabled }) => useDocCoreSwitches(primaryScope(), { enabled }), { initialProps: { enabled: true } })
    await settle(() => h.waiting![0].answer(answer([core('markdown')])))
    expect(view.result.current.data).not.toBeNull()
    view.rerender({ enabled: false })
    view.rerender({ enabled: true })
    expect(view.result.current.data).toBeNull()
  })
})
