// guard: agents as tiles or a list is the person's own choice, kept on
// their home server (`/cli/me/homes`'s `view`, homes-view-v1), fail loud:
//   - never chosen: the list in both, Desktop mode or not, as the switch
//     says; unknown words read as never chosen;
//   - one switch sets both views; the last known value is on this computer,
//     so a start draws it at once, before any server answers;
//   - the choice goes to `me/homes/view` with the two words only (the
//     person is the login's, never the body's);
//   - a home server without homes-view-v1: kept here, said so; once the
//     server has it and holds nothing, this computer's choice goes once;
//   - two devices of one person follow each other through the Homes read;
//     two people on one server never see or change each other's.

import { beforeEach, describe, expect, it, vi } from 'vitest'
import {
  AGENTS_VIEW_UNSET,
  agentsViewFor,
  agentsViewSwitchOn,
  homeShowsTiles,
  parseAgentsView,
  serverShowsTiles,
  type AgentsView,
} from '@/lib/agents-view'

/** A home server keyed by person, as `/cli/me/homes` is: each login
 *  reads and sets only its own person's view. */
function fakeServer(): { view: (person: string) => AgentsView; set: (person: string, body: Record<string, unknown>) => void; bodies: unknown[] } {
  const views: Record<string, AgentsView> = {}
  const bodies: unknown[] = []
  return {
    view: (person) => views[person] ?? AGENTS_VIEW_UNSET,
    set: (person, body) => {
      bodies.push(body)
      const now = views[person] ?? AGENTS_VIEW_UNSET
      views[person] = parseAgentsView({ ...now, ...body })
    },
    bodies,
  }
}

type Store = typeof import('./agents-view')

/** One device: a fresh copy of the store with its own storage, linked to
 *  `server` as `person`. */
async function device(server: ReturnType<typeof fakeServer>, person: string, supported: { on: boolean }, saved: string | null = null): Promise<Store> {
  vi.resetModules()
  const data = new Map<string, string>()
  if (saved !== null) data.set('k2.agentsView.v1', saved)
  vi.stubGlobal('localStorage', {
    getItem: (k: string) => data.get(k) ?? null,
    setItem: (k: string, v: string) => void data.set(k, v),
    removeItem: (k: string) => void data.delete(k),
  })
  const mod = await import('./agents-view')
  mod.linkAgentsView({
    supported: () => supported.on,
    send: async (view) => server.set(person, view as unknown as Record<string, unknown>),
  })
  return mod
}

const pull = (server: ReturnType<typeof fakeServer>, person: string) => ({ cursor: 1, changes: [], view: server.view(person) })

describe('guard: the agents view rules', () => {
  it('never chosen is the list in both views, as the switch shows', () => {
    expect(serverShowsTiles(AGENTS_VIEW_UNSET)).toBe(false)
    expect(homeShowsTiles(AGENTS_VIEW_UNSET)).toBe(false)
    expect(agentsViewSwitchOn(AGENTS_VIEW_UNSET)).toBe(false)
  })
  it('the Server view is what the switch shows, whatever a home server holds', () => {
    for (const home of ['tiles', 'list', null] as const)
      for (const server of ['tiles', 'list', null] as const)
        expect(serverShowsTiles({ home, server }), `${home} ${server}`).toBe(agentsViewSwitchOn({ home, server }))
  })
  it('a choice sets both views', () => {
    expect(serverShowsTiles(agentsViewFor(true))).toBe(true)
    expect(serverShowsTiles(agentsViewFor(false))).toBe(false)
    expect(homeShowsTiles(agentsViewFor(true))).toBe(true)
    expect(agentsViewFor(true)).toEqual({ home: 'tiles', server: 'tiles' })
    expect(agentsViewFor(false)).toEqual({ home: 'list', server: 'list' })
  })
  it('unknown words and shapes read as never chosen', () => {
    expect(parseAgentsView({ home: 'grid', server: 7 })).toEqual(AGENTS_VIEW_UNSET)
    expect(parseAgentsView(null)).toEqual(AGENTS_VIEW_UNSET)
    expect(parseAgentsView([])).toEqual(AGENTS_VIEW_UNSET)
    expect(parseAgentsView({ home: 'tiles', server: null })).toEqual({ home: 'tiles', server: null })
  })
})

describe('guard: the agents view store', () => {
  beforeEach(() => {
    vi.unstubAllGlobals()
  })

  it('draws the last known choice at start, before the server answers', async () => {
    const server = fakeServer()
    const d = await device(server, 'owner', { on: true }, JSON.stringify({ view: { home: 'tiles', server: 'tiles' }, unsent: false }))
    expect(d.useAgentsViewStore.getState().view).toEqual({ home: 'tiles', server: 'tiles' })
  })

  it('the switch sends both words to the person route, nothing else', async () => {
    const server = fakeServer()
    const d = await device(server, 'owner', { on: true })
    d.useAgentsViewStore.getState().setTiles(true)
    await vi.waitFor(() => expect(server.bodies).toHaveLength(1))
    expect(server.bodies[0]).toEqual({ home: 'tiles', server: 'tiles' })
    expect(Object.keys(server.bodies[0] as object).sort()).toEqual(['home', 'server'])
    await vi.waitFor(() => expect(d.useAgentsViewStore.getState().unsent).toBe(false))
  })

  it('the Homes link posts to me/homes/view and reads the view off every Homes read', async () => {
    const { readFileSync } = await import('node:fs')
    const { fileURLToPath } = await import('node:url')
    const src = readFileSync(fileURLToPath(new URL('../lib/homes-sync/index.ts', import.meta.url)), 'utf8')
    expect(src).toContain("daemonCliPost(localScope(), 'me/homes/view', view")
    expect(src).toMatch(/'me\/homes'[\s\S]{0,200}noteServer\(raw\)/)
    expect(src).toContain('linkAgentsView(localAgentsViewLink())')
  })

  it('an older home server keeps it here, says so, and gets it once it can', async () => {
    const server = fakeServer()
    const supported = { on: false }
    const d = await device(server, 'owner', supported)
    d.useAgentsViewStore.getState().setTiles(true)
    expect(d.useAgentsViewStore.getState().localOnly).toBe(true)
    d.useAgentsViewStore.getState().noteServer({ cursor: 1, changes: [] })
    expect(server.bodies).toHaveLength(0)
    expect(d.useAgentsViewStore.getState().view).toEqual({ home: 'tiles', server: 'tiles' })
    // The server is updated: it holds nothing, so this computer's choice goes.
    supported.on = true
    d.useAgentsViewStore.getState().noteServer(pull(server, 'owner'))
    await vi.waitFor(() => expect(server.view('owner')).toEqual({ home: 'tiles', server: 'tiles' }))
    await vi.waitFor(() => expect(d.useAgentsViewStore.getState().localOnly).toBe(false))
    // Once: a later read with the choice there sends nothing more.
    d.useAgentsViewStore.getState().noteServer(pull(server, 'owner'))
    await Promise.resolve()
    expect(server.bodies).toHaveLength(1)
  })

  it('two devices of one person follow each other through the Homes read', async () => {
    const server = fakeServer()
    const a = await device(server, 'owner', { on: true })
    a.useAgentsViewStore.getState().setTiles(true)
    await vi.waitFor(() => expect(server.view('owner').home).toBe('tiles'))
    const b = await device(server, 'owner', { on: true })
    expect(b.useAgentsViewStore.getState().view).toEqual(AGENTS_VIEW_UNSET)
    // homes_changed → B reads again.
    b.useAgentsViewStore.getState().noteServer(pull(server, 'owner'))
    expect(b.useAgentsViewStore.getState().view).toEqual({ home: 'tiles', server: 'tiles' })
    b.useAgentsViewStore.getState().setTiles(false)
    await vi.waitFor(() => expect(server.view('owner').home).toBe('list'))
  })

  it('two people on one server never see or change each other\'s', async () => {
    const server = fakeServer()
    const alice = await device(server, 'alice', { on: true })
    alice.useAgentsViewStore.getState().setTiles(true)
    await vi.waitFor(() => expect(server.view('alice').home).toBe('tiles'))
    const bob = await device(server, 'bob', { on: true })
    bob.useAgentsViewStore.getState().noteServer(pull(server, 'bob'))
    expect(bob.useAgentsViewStore.getState().view).toEqual(AGENTS_VIEW_UNSET)
    bob.useAgentsViewStore.getState().setTiles(false)
    await vi.waitFor(() => expect(server.view('bob').home).toBe('list'))
    expect(server.view('alice')).toEqual({ home: 'tiles', server: 'tiles' })
  })
})
