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
  gets: [] as { route: string; params: unknown }[],
  posts: [] as { route: string; body: unknown }[],
  fail: null as Error | null,
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_s: unknown, route: string, params: unknown) => {
    cli.gets.push({ route, params })
    if (route === 'sudo/whoami') return { status: 'ok', workspace: 'ada', fenced: cli.fenced, isolationMode: cli.fenced ? 'fence' : 'off', root: 'none' }
    throw new Error(`unexpected GET ${route}`)
  }),
  daemonCliPost: vi.fn(async (_s: unknown, route: string, body: { value: boolean }) => {
    cli.posts.push({ route, body })
    if (cli.fail) throw cli.fail
    cli.fenced = body.value
    return { ok: true, workspace: 'ada', toggle: 'fence', fence: body.value }
  }),
  isHostSwitchedError: () => false,
}))
const role = vi.hoisted(() => ({ current: 'owner' as string | null }))
vi.mock('@/components/Presence/PresenceKickButton', () => ({ fetchViewerRole: vi.fn(async () => role.current) }))

import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { AgentFenceToggle, FOLDER_FENCE_LABEL } from './AgentFenceToggle'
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
    await waitFor(() => expect(cli.gets.length).toBe(1))
    await new Promise((r) => setTimeout(r, 0))
    expect(screen.queryByRole('switch', { name: FOLDER_FENCE_LABEL })).toBeNull()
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
})
