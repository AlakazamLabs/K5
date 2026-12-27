// @vitest-environment jsdom
// "Let <name> answer these" only where this window's Settings are that
// server's, and only for the server it was read from: the window's scope is
// one object for every server, so when the window moves, the offer goes with
// the server it came from. Bites: drop the `isPrimary` check, `host` from the
// effect or the offer, or either `here()` in LetAdminAnswer.

import { describe, expect, it, vi, afterEach, beforeEach } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

interface Held {
  /** The server the window was on when this was asked. */
  at: string
  what: string
  answer: (v: unknown) => void
}
const h = vi.hoisted(() => ({ asked: [] as Held[], opened: [] as string[] }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
const hold = vi.hoisted(() => (scope: { hostKey: string }, what: string) => new Promise((answer) => h.asked.push({ at: scope.hostKey, what, answer })))

vi.mock('@/components/Presence/PresenceKickButton', () => ({ fetchViewerRole: (scope: { hostKey: string }) => hold(scope, 'role') }))
vi.mock('@/lib/daemon-cli', async (actual) => ({ ...(await actual<object>()), daemonCliGet: (scope: { hostKey: string }, route: string) => (route === 'admin-agent/list' ? hold(scope, route) : Promise.reject(new Error(`not here: ${route}`))) }))
vi.mock('@/components/Settings/open-admin-agent-settings', async (actual) => ({ ...(await actual<object>()), openAdminAgentSettings: (group: string) => h.opened.push(group) }))

import { LetAdminAnswer, adminToOffer } from './LetAdminAnswer'
import { ADMIN_AGENT_QUESTIONS_FEATURE } from '@/components/Settings/sections/AdminAgentQuestionsRow'
import { __resetServerScopesForTests, noteServerVersion, primaryScope, type ServerScope } from '@/kessel/server-scope'
import { rereadServerFeatures } from '@/lib/reread-features'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const server = (name: string): ConnectHost => ({ id: name, label: name, hostname: `${name}.example`, port: 443, secure: true, token: 't' }) as unknown as ConnectHost
const A = server('a')
const B = server('b')
const LIST = 'admin-agent/list'
const listOf = (name: string): unknown => ({ choices: [{ workspace: `w-${name}`, name, on: true, answersQuestions: false }] })

/** The window on `to`, as the server switcher does it. */
const move = (to: ConnectHost): Promise<void> => act(async () => useConnectHostStore.setState({ activeHost: to }))

/** A person signs in on A, the window's own server. */
const signIn = (token: string, restricted = false): Promise<void> => act(async () => useConnectHostStore.getState().setHostToken('a', token, { signIn: true, restricted }))

/** Answer the oldest open `what` asked on `on`. */
async function answer(on: ConnectHost, what: string, v: unknown): Promise<void> {
  const i = h.asked.findIndex((q) => q.at === on.hostname && q.what === what)
  if (i < 0) throw new Error(`${what} was not asked on ${on.hostname}: ${JSON.stringify(h.asked)}`)
  const [q] = h.asked.splice(i, 1)
  await act(async () => {
    q!.answer(v)
    await new Promise((r) => setTimeout(r, 0))
  })
}
const askedOn = (on: ConnectHost): string[] => h.asked.filter((q) => q.at === on.hostname).map((q) => q.what)
const offered = (): string | null => screen.queryByRole('button')?.textContent ?? null
const draw = (scope: ServerScope = primaryScope()): unknown => render(<LetAdminAnswer scope={scope} projectId="w-bee" needsYou />)
const knows = (on: ConnectHost, has: boolean): void => noteServerVersion(on.hostname, '9.9.9', has ? [ADMIN_AGENT_QUESTIONS_FEATURE] : [])

// The stores read again when the window moves; no server is behind these names.
vi.stubGlobal('fetch', () => Promise.reject(new Error('no server in this test')))

beforeEach(() => {
  h.asked.length = 0
  h.opened.length = 0
  __resetServerScopesForTests()
  knows(A, true)
  knows(B, true)
  useConnectHostStore.setState({ activeHost: A, hosts: [A, B], restrictedHosts: [] })
})
afterEach(() => {
  cleanup()
  useConnectHostStore.setState({ activeHost: 'local' })
})

/** The offer of server A, shown. */
async function shownOnA(): Promise<void> {
  draw()
  await answer(A, 'role', 'owner')
  await answer(A, LIST, listOf('KesselA'))
  expect(offered()).toBe('Let KesselA answer these')
}

describe('LetAdminAnswer', () => {
  it('offers the admin agent that is on while none answers yet, and never on its own sessions', () => {
    const kes = { workspace: 'p-kes', name: 'Kes', on: true, answersQuestions: false }
    expect(adminToOffer([kes, { workspace: 'x', name: 'X', on: false, answersQuestions: false }], 'p-bee')).toBe('Kes')
    expect(adminToOffer([{ ...kes, answersQuestions: true }], 'p-bee')).toBeNull()
    expect(adminToOffer([{ ...kes, answersQuestions: undefined }], 'p-bee')).toBeNull()
    expect(adminToOffer([{ ...kes, on: false }], 'p-bee')).toBeNull()
    expect(adminToOffer([kes], 'p-kes')).toBeNull()
  })

  it('only while somebody waits, only on a server that has the switch, only for an Owner', async () => {
    render(<LetAdminAnswer scope={primaryScope()} projectId="w-bee" needsYou={false} />)
    knows(A, false)
    draw()
    expect(h.asked).toEqual([])
    cleanup()
    knows(A, true)
    draw()
    await answer(A, 'role', 'admin')
    expect(h.asked).toEqual([])
    expect(offered()).toBeNull()
  })

  it('is offered for this window’s own server, and opens its Settings', async () => {
    await shownOnA()
    fireEvent.click(screen.getByRole('button', { name: 'Let KesselA answer these' }))
    expect(h.opened).toEqual(['questions'])
  })

  it('is not offered on another server’s room', async () => {
    draw({ id: 'host:b', isPrimary: false, hostKey: 'b.example', connectionKey: 'b', serverSupports: () => true } as unknown as ServerScope)
    expect(h.asked).toEqual([])
    expect(offered()).toBeNull()
  })

  it('the window moves before the list comes: it is dropped', async () => {
    draw()
    await answer(A, 'role', 'owner')
    await move(B)
    await answer(A, LIST, listOf('KesselA'))
    expect(offered()).toBeNull()
    await answer(B, 'role', 'member')
    expect(offered()).toBeNull()
    expect(askedOn(B)).toEqual([])
  })

  it('the window moves between the two requests: the other server gets no list request', async () => {
    draw()
    await move(B)
    await answer(A, 'role', 'owner')
    expect(askedOn(B)).not.toContain(LIST)
    await answer(B, 'role', 'member')
    expect(h.asked).toEqual([])
    expect(offered()).toBeNull()
  })

  it('the window moves to a server where the person is a Member: the offer goes at once', async () => {
    await shownOnA()
    await move(B)
    expect(offered()).toBeNull()
    await answer(B, 'role', 'member')
    expect(offered()).toBeNull()
  })

  it('the window moves to a server without the switch: the offer goes, nothing is asked', async () => {
    knows(B, false)
    await shownOnA()
    await move(B)
    expect(offered()).toBeNull()
    expect(h.asked).toEqual([])
  })

  it('the window moves to a server of the same Owner: that server’s own is offered', async () => {
    await shownOnA()
    await move(B)
    await answer(B, 'role', 'owner')
    await answer(B, LIST, listOf('KesselB'))
    expect(offered()).toBe('Let KesselB answer these')
  })

  it('somebody else signs in on the same server: the offer goes, and comes back only for an Owner', async () => {
    await shownOnA()
    await signIn('t-member')
    expect(offered()).toBeNull()
    await answer(A, 'role', 'member')
    expect(offered()).toBeNull()
    expect(h.asked).toEqual([])
    await signIn('t-owner')
    expect(offered()).toBeNull()
    await answer(A, 'role', 'owner')
    await answer(A, LIST, listOf('KesselA'))
    expect(offered()).toBe('Let KesselA answer these')
  })

  it('signed out, then somebody else in: gone from the first step on', async () => {
    await shownOnA()
    await act(async () => useConnectHostStore.getState().expireSession('a'))
    expect(offered()).toBeNull()
    await signIn('t-member')
    expect(offered()).toBeNull()
    expect(askedOn(A).filter((w) => w === LIST)).toEqual([])
  })

  it('somebody signs in with a temporary password: the offer goes', async () => {
    await shownOnA()
    await signIn('t-new', true)
    expect(offered()).toBeNull()
  })

  it('somebody else signs in between the two requests: no list request as them', async () => {
    draw()
    await signIn('t-member')
    await answer(A, 'role', 'owner')
    expect(askedOn(A)).not.toContain(LIST)
    expect(offered()).toBeNull()
  })

  it('the same login’s silent renewal keeps the offer', async () => {
    await shownOnA()
    await act(async () => useConnectHostStore.getState().setHostToken('a', 't-renewed', { silent: true }))
    expect(offered()).toBe('Let KesselA answer these')
  })

  it('the switch is turned on meanwhile: it is asked again, and the offer goes', async () => {
    await shownOnA()
    vi.spyOn(console, 'warn').mockImplementationOnce(() => {})
    await act(() => rereadServerFeatures({ ...A, creds: () => Promise.reject(new Error('not now')) } as unknown as ServerScope))
    await answer(A, 'role', 'owner')
    await answer(A, LIST, { choices: [{ workspace: 'w-kes', name: 'KesselA', on: true, answersQuestions: true }] })
    expect(offered()).toBeNull()
  })

  it('pressed before the window drew the other server: nothing opens', async () => {
    const at = { id: 'primary', isPrimary: true, hostKey: A.hostname, connectionKey: 'a', serverSupports: () => true }
    draw(at as unknown as ServerScope)
    await answer(A, 'role', 'owner')
    await answer(A, LIST, listOf('KesselA'))
    at.connectionKey = 'b'
    fireEvent.click(screen.getByRole('button'))
    expect(h.opened).toEqual([])
  })

  it('the server’s features are read again: it is asked then', async () => {
    knows(A, false)
    draw()
    expect(h.asked).toEqual([])
    knows(A, true)
    vi.spyOn(console, 'warn').mockImplementationOnce(() => {})
    await act(() => rereadServerFeatures({ ...A, creds: () => Promise.reject(new Error('not now')) } as unknown as ServerScope))
    expect(askedOn(A)).toEqual(['role'])
  })

  it('a name is plain text of its own direction', async () => {
    draw()
    await answer(A, 'role', 'owner')
    await answer(A, LIST, listOf('Kes\u202Esel'))
    expect(screen.getByRole('button').querySelector('bdi')?.textContent).toBe('Kes[U+202E]sel')
  })
})
