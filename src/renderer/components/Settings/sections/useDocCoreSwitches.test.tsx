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
  posts: [] as Array<{ route: string; body: unknown }>,
  postError: null as Error | null,
  report: null as unknown,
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
    daemonCliGet: primaryOnly(async (route: string) => {
      h.gets.push(route)
      return h.cores
    }),
    daemonCliPost: primaryOnly(async (route: string, body: unknown) => {
      h.posts.push({ route, body })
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
import { primaryScope } from '@/kessel/server-scope'
import { ActionNote } from './ActionNote'
import { turnOffMessage } from './multiplayer-cores-api'
import { coreFlipLines, groupOn, useDocCoreSwitches, useFlipNote, type DocCoreSwitches, type FlipResult } from './useDocCoreSwitches'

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
    expect(r.current.data?.cores.map((c) => c.types)).toEqual([[{ id: 'plain', on: true }], null])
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
    expect(h.posts).toEqual([{ route: 'settings/update', body: { multiplayerCores: { cad: true, blend: true, fab: true } } }])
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
    expect(h.posts).toEqual([{ route: 'settings/update', body: { multiplayerCores: { cad: false, blend: false, fab: false } } }])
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
