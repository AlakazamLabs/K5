// @vitest-environment jsdom
// "Folder fence (Beta)" in an agent's Permissions:
//   - its state is the daemon's `fenced` (sudo/whoami?workspace=<project id>);
//   - the Owner turns it on and off, an Admin only on (off shows why), a
//     Member never sees it;
//   - a flip posts exactly agent-access/set {toggle: 'fence', workspace, value};
//   - a refusal puts it back with the daemon's words;
//   - a server that can't fence (/boot-status agentIsolation.landlock) shows
//     it disabled with the daemon's reason, and so does a fence_unavailable
//     refusal.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-reconnect', () => ({ onDaemonConnected: vi.fn() }))
const cli = vi.hoisted(() => ({
  fenced: false as boolean,
  // Per workspace id: a whoami answer held until the test lets it go.
  hold: {} as Record<string, Promise<boolean>>,
  postHold: null as Promise<void> | null,
  gets: [] as { route: string; params: unknown }[],
  posts: [] as { route: string; body: unknown }[],
  fail: null as Error | null,
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_s: unknown, route: string, params: unknown) => {
    cli.gets.push({ route, params })
    if (route === 'sudo/whoami') {
      const ws = (params as { workspace: string }).workspace
      const fenced = ws in cli.hold ? await cli.hold[ws] : cli.fenced
      return { status: 'ok', workspace: ws, fenced, isolationMode: fenced ? 'fence' : 'off', root: 'none' }
    }
    throw new Error(`unexpected GET ${route}`)
  }),
  daemonCliPost: vi.fn(async (_s: unknown, route: string, body: { value: boolean }) => {
    cli.posts.push({ route, body })
    if (cli.postHold) await cli.postHold
    if (cli.fail) throw cli.fail
    cli.fenced = body.value
    return { ok: true, workspace: 'ada', toggle: 'fence', fence: body.value }
  }),
  isHostSwitchedError: () => false,
}))
const role = vi.hoisted(() => ({ current: 'owner' as string | null }))
vi.mock('@/components/Presence/PresenceKickButton', () => ({ fetchViewerRole: vi.fn(async () => role.current) }))

import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { act } from '@testing-library/react'
import { AgentFenceGroups, AgentFenceToggle, FOLDER_FENCE_LABEL } from './AgentFenceToggle'
import { useConnectHostStore } from '@/stores/connect-host'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import type { ServerScope } from '@/kessel/server-scope'
import type { ProjectWithWorkspaces } from '@/stores/projects'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const project = { id: 'ada', name: 'Ada', path: '/ws/ada', handle: 'ada' } as unknown as ProjectWithWorkspaces
const scope = {
  hostKey: 'local',
  serverSupports: () => true,
  creds: async () => ({ host: '127.0.0.1', port: 1, token: 'tok', secure: false }),
  httpBase: async () => 'http://127.0.0.1:1',
} as unknown as ServerScope

let landlock: unknown = { abi: 6 }
let bootUrls: string[] = []

beforeEach(() => {
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string) => {
      bootUrls.push(url)
      if (!url.startsWith('http://127.0.0.1:1/boot-status')) throw new Error(`unexpected fetch ${url}`)
      return new Response(JSON.stringify({ phase: 'ready', agentIsolation: { identity: 'on', landlock } }), { status: 200 })
    }),
  )
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  cli.fenced = false
  cli.hold = {}
  cli.postHold = null
  cli.gets = []
  cli.posts = []
  cli.fail = null
  role.current = 'owner'
  landlock = { abi: 6 }
  bootUrls = []
})

async function ready(): Promise<HTMLButtonElement> {
  render(<AgentFenceToggle project={project} scope={scope} />)
  const sw = (await screen.findByRole('switch', { name: FOLDER_FENCE_LABEL })) as HTMLButtonElement
  await waitFor(() => expect(cli.gets.length).toBe(1))
  await waitFor(() => expect(bootUrls.length).toBe(1))
  return sw
}

describe('Folder fence (Beta) per agent', () => {
  it('the Owner turns it on, then off; the POST body is exactly the route’s', async () => {
    const sw = await ready()
    await waitFor(() => expect(sw.disabled).toBe(false))
    expect(cli.gets).toEqual([{ route: 'sudo/whoami', params: { workspace: 'ada' } }])
    expect(sw.getAttribute('aria-checked')).toBe('false')
    expect(screen.getByText(/No root while fenced \(no installs, no sudo cards\)/)).toBeTruthy()

    fireEvent.click(sw)
    expect(sw.getAttribute('aria-checked')).toBe('true') // optimistic
    await waitFor(() => expect(cli.posts).toEqual([{ route: 'agent-access/set', body: { toggle: 'fence', workspace: '/ws/ada', value: true } }]))
    await waitFor(() => expect(sw.disabled).toBe(false))
    expect(sw.getAttribute('aria-checked')).toBe('true')

    fireEvent.click(sw)
    await waitFor(() => expect(cli.posts[1]).toEqual({ route: 'agent-access/set', body: { toggle: 'fence', workspace: '/ws/ada', value: false } }))
    await waitFor(() => expect(sw.getAttribute('aria-checked')).toBe('false'))
    expect(Object.keys(cli.posts[0].body as object).sort()).toEqual(['toggle', 'value', 'workspace'])
  })

  it('an Admin turns it on', async () => {
    role.current = 'admin'
    const sw = await ready()
    await waitFor(() => expect(sw.disabled).toBe(false))
    fireEvent.click(sw)
    await waitFor(() => expect(cli.posts).toEqual([{ route: 'agent-access/set', body: { toggle: 'fence', workspace: '/ws/ada', value: true } }]))
    await waitFor(() => expect(sw.getAttribute('aria-checked')).toBe('true'))
  })

  it("an Admin can't turn it off: disabled, with the one-line reason", async () => {
    role.current = 'admin'
    cli.fenced = true
    const sw = await ready()
    await waitFor(() => expect(sw.getAttribute('aria-checked')).toBe('true'))
    await screen.findByText("Only the server's owner turns an agent's fence off.")
    expect(sw.disabled).toBe(true)
    fireEvent.click(sw)
    await new Promise((r) => setTimeout(r, 0))
    expect(cli.posts).toEqual([])
    expect(sw.getAttribute('aria-checked')).toBe('true')
  })

  it('a Member never sees it', async () => {
    role.current = 'member'
    render(<AgentFenceToggle project={project} scope={scope} />)
    await new Promise((r) => setTimeout(r, 20))
    expect(screen.queryByRole('switch', { name: FOLDER_FENCE_LABEL })).toBeNull()
    expect(screen.queryByText('Folder fence')).toBeNull()
    // Nothing else asked of the server for a Member.
    expect(cli.gets).toEqual([])
    expect(bootUrls).toEqual([])
  })

  it("a refusal puts it back and shows the daemon's message", async () => {
    cli.fail = new DaemonHttpError('only the owner or an admin login may change agent access', 403, 'forbidden')
    const sw = await ready()
    await waitFor(() => expect(sw.disabled).toBe(false))
    fireEvent.click(sw)
    expect(sw.getAttribute('aria-checked')).toBe('true')
    const msg = await screen.findByTestId('agent-folder-fence-error')
    expect(msg.textContent).toBe('only the owner or an admin login may change agent access')
    expect(sw.getAttribute('aria-checked')).toBe('false')
    await waitFor(() => expect(sw.disabled).toBe(false))
  })

  it("a server that can't fence shows it disabled with the daemon's reason", async () => {
    landlock = { abi: null, why: 'Landlock is Linux only' }
    const sw = await ready()
    const reason = await screen.findByTestId('agent-folder-fence-reason')
    expect(reason.textContent).toBe("This server can't fence an agent's folders: Landlock is Linux only")
    expect(sw.disabled).toBe(true)
    expect(sw.getAttribute('aria-checked')).toBe('false')
    fireEvent.click(sw)
    await new Promise((r) => setTimeout(r, 0))
    expect(cli.posts).toEqual([])
  })

  it("a fence_unavailable refusal leaves it off and disabled with the daemon's reason", async () => {
    cli.fail = new DaemonHttpError("this machine can't fence an agent's folders: this kernel has no Landlock", 409, 'fence_unavailable')
    const sw = await ready()
    await waitFor(() => expect(sw.disabled).toBe(false))
    fireEvent.click(sw)
    const reason = await screen.findByTestId('agent-folder-fence-reason')
    expect(reason.textContent).toBe("this machine can't fence an agent's folders: this kernel has no Landlock")
    expect(sw.getAttribute('aria-checked')).toBe('false')
    await waitFor(() => expect(sw.disabled).toBe(true))
  })

  it('off is the default: nothing is posted on its own', async () => {
    const sw = await ready()
    await waitFor(() => expect(sw.disabled).toBe(false))
    expect(sw.getAttribute('aria-checked')).toBe('false')
    expect(cli.posts).toEqual([])
  })

  // Bite: keep on/refusedOn across agents, or apply a late answer.
  it("switching agents starts over: A's refusal and A's state never reach B, and a late answer for B never lands on A", async () => {
    const ben = { id: 'ben', name: 'Ben', path: '/ws/ben', handle: 'ben' } as unknown as ProjectWithWorkspaces
    cli.fail = new DaemonHttpError("this agent's workspace is your home folder", 409, 'fence_unavailable')
    const { rerender } = render(<AgentFenceToggle project={project} scope={scope} />)
    const sw = (await screen.findByRole('switch', { name: FOLDER_FENCE_LABEL })) as HTMLButtonElement
    await waitFor(() => expect(sw.disabled).toBe(false))
    fireEvent.click(sw)
    await screen.findByText("this agent's workspace is your home folder")
    cli.fail = null
    // B's whoami is still on its way when B is shown.
    let letBenGo: (v: boolean) => void = () => {}
    cli.hold.ben = new Promise<boolean>((r) => (letBenGo = r))
    rerender(<AgentFenceToggle project={ben} scope={scope} />)
    const swB = (await screen.findByRole('switch', { name: FOLDER_FENCE_LABEL })) as HTMLButtonElement
    await waitFor(() => expect(cli.gets.some((g) => (g.params as { workspace: string }).workspace === 'ben')).toBe(true))
    expect(swB.disabled).toBe(true) // not A's value: nothing to flip until B's answer
    expect(screen.queryByText("this agent's workspace is your home folder")).toBeNull()
    fireEvent.click(swB)
    expect(cli.posts.filter((p) => (p.body as { workspace: string }).workspace === '/ws/ben')).toEqual([])
    await act(async () => letBenGo(true))
    await waitFor(() => expect(swB.getAttribute('aria-checked')).toBe('true'))
    await waitFor(() => expect(swB.disabled).toBe(false))

    // A flip for B still in flight when A comes back: its answer is B's, not A's.
    let letPostGo: () => void = () => {}
    cli.postHold = new Promise<void>((r) => (letPostGo = r))
    fireEvent.click(swB)
    await waitFor(() => expect(cli.posts.at(-1)).toEqual({ route: 'agent-access/set', body: { toggle: 'fence', workspace: '/ws/ben', value: false } }))
    cli.fenced = true // A is fenced (an owner turned it on elsewhere)
    rerender(<AgentFenceToggle project={project} scope={scope} />)
    const swA = (await screen.findByRole('switch', { name: FOLDER_FENCE_LABEL })) as HTMLButtonElement
    await waitFor(() => expect(swA.getAttribute('aria-checked')).toBe('true'))
    await waitFor(() => expect(swA.disabled).toBe(false))
    // B's answer (fence off) lands now: it is not A's.
    await act(async () => letPostGo())
    await new Promise((r) => setTimeout(r, 10))
    expect(swA.getAttribute('aria-checked')).toBe('true')
    expect(swA.disabled).toBe(false)
  })

  // Bite: depend on the scope object alone (one object for every server).
  it("moving the window to another server reads the role and the server's fence again", async () => {
    let host = 'one'
    const moving = { ...scope, id: 'primary', get connectionKey() { return host } } as unknown as ServerScope
    render(<AgentFenceGroups project={project} scope={moving} />)
    const sw = (await screen.findByRole('switch', { name: FOLDER_FENCE_LABEL })) as HTMLButtonElement
    await waitFor(() => expect(sw.disabled).toBe(false))
    expect(screen.queryByTestId('agent-folder-fence-reason')).toBeNull()
    // Server two: an Admin there, on a server that can't fence.
    role.current = 'admin'
    landlock = { abi: null, why: 'Landlock is Linux only' }
    try {
      await act(async () => {
        host = 'two'
        useConnectHostStore.setState({ activeHost: { id: 'o', label: 'o', hostname: 'two.example', port: 1, secure: true, token: 't' } as never })
      })
      const reason = await screen.findByTestId('agent-folder-fence-reason')
      expect(reason.textContent).toBe("This server can't fence an agent's folders: Landlock is Linux only")
      const sw2 = screen.getByRole('switch', { name: FOLDER_FENCE_LABEL }) as HTMLButtonElement
      expect(sw2.disabled).toBe(true)
      expect(bootUrls.filter((u) => u.includes('/boot-status')).length).toBe(2)
    } finally {
      await act(async () => {
        useConnectHostStore.setState({ activeHost: 'local' })
      })
    }
  })

  // Bite: re-read without waiting (the switch moves again on the rolled-back value).
  it('fence_not_applied: the switch waits for the daemon\'s state before it can move again', async () => {
    const sw = await ready()
    await waitFor(() => expect(sw.disabled).toBe(false))
    cli.fail = new DaemonHttpError("ada's fence is on for its new terminals, but this still runs without it: job 7", 500, 'fence_not_applied')
    let letGo: (v: boolean) => void = () => {}
    cli.hold.ada = new Promise<boolean>((r) => (letGo = r))
    fireEvent.click(sw)
    await screen.findByText(/still runs without it/)
    await waitFor(() => expect(cli.gets.length).toBe(2))
    expect(sw.disabled).toBe(true)
    await act(async () => letGo(true))
    await waitFor(() => expect(sw.getAttribute('aria-checked')).toBe('true'))
    await waitFor(() => expect(sw.disabled).toBe(false))
  })
})
