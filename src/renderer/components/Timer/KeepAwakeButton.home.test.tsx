// @vitest-environment jsdom

// On Home, Keep awake is the computer in front of you, read from its own
// daemon through the local scope, even while the window is on another
// server. Elsewhere the window's server keeps its own Keep awake. With no
// daemon here the menu says so and offers no controls.

import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  remote: true,
  mac: true,
  get: vi.fn(),
  post: vi.fn(),
}))

vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: (...a: unknown[]) => h.get(...a),
  daemonCliPost: (...a: unknown[]) => h.post(...a),
}))

vi.mock('@/stores/connect-host', () => ({
  useConnectHostStore: (sel: (s: { activeHost: 'local' | { id: string; label: string } }) => unknown) =>
    sel({ activeHost: h.remote ? { id: 'build-box', label: 'Build box' } : 'local' }),
  onActiveHostChange: () => () => {},
}))

vi.mock('@/lib/desktop-chrome', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/desktop-chrome')>()
  return { ...actual, isMacPlatform: () => h.mac }
})

import KeepAwakeButton from './KeepAwakeButton'
import { resetKeepAwakeForTests } from '@/stores/keep-awake'
import { usePageViewStore } from '@/stores/page-view'
import { LOCAL_HOME_HOST } from '@/lib/host-key'
import type { ServerScope } from '@/kessel/server-scope'
import type { KeepAwakeStatus } from '@/lib/keep-awake'
import { PRODUCT_NAME } from '@/lib/brand'

function status(over: Partial<KeepAwakeStatus>): KeepAwakeStatus {
  return {
    mode: 'always',
    state: 'lid_open_only',
    label: 'Awake (lid open only)',
    detail: 'Lid closed will still sleep: the power helper is not set up on this Mac',
    held: true,
    lidHeld: false,
    workingSessions: 0,
    powerSource: { onAc: true, batteryPercent: 90 },
    batteryFloorPercent: 20,
    alsoOnBattery: false,
    lidClosed: true,
    lidSwitch: true,
    lidSetup: 'needs_setup',
    lidSetupDetail: 'Set up installs a small helper. macOS asks once for an admin password.',
    canSetUp: true,
    canApproveLid: true,
    canChange: true,
    lidDialogDeclined: false,
    platform: 'macos',
    ...over,
  }
}

/** This computer's daemon answers with THIS_COMPUTER, the window's server with ITS_OWN. */
const THIS_COMPUTER = status({})
const ITS_OWN = status({
  mode: 'working',
  state: 'waiting',
  label: 'Keep awake: waiting for agents',
  detail: 'Not holding. It holds while any agent is working, and for 1 minute after.',
  held: false,
  lidSwitch: false,
  lidClosed: false,
  lidSetup: 'unknown',
  lidSetupDetail: '',
  canSetUp: false,
  canApproveLid: false,
  platform: 'linux',
})

// isPrimary first: the window's scope reads the connect-host store for its key.
const isLocal = (scope: ServerScope): boolean => !scope.isPrimary && scope.hostKey === LOCAL_HOME_HOST

function answerBoth(): void {
  h.get.mockImplementation(async (scope: ServerScope) => ({ keepAwake: isLocal(scope) ? THIS_COMPUTER : ITS_OWN }))
}

async function openMenu(): Promise<HTMLElement> {
  render(<KeepAwakeButton />)
  const mug = await screen.findByTestId('keep-awake')
  fireEvent.click(mug)
  return screen.findByTestId('keep-awake-menu')
}

beforeEach(() => {
  cleanup()
  localStorage.setItem('k2.nav.homeServer', '0')
  h.remote = true
  h.mac = true
  h.get.mockReset()
  h.post.mockReset()
  resetKeepAwakeForTests()
  usePageViewStore.setState({ page: 'home' })
})

describe('Keep awake on Home', () => {
  it('guard: with the window on another server, Home reads this computer’s own daemon through the local scope', async () => {
    answerBoth()
    await openMenu()
    const scopes = h.get.mock.calls.map((c) => c[0] as ServerScope)
    expect(scopes.length).toBeGreaterThan(0)
    for (const s of scopes) {
      expect(isLocal(s)).toBe(true)
      expect(s.isRemote).toBe(false)
    }
    expect(h.get.mock.calls[0][1]).toBe('power/status')
    expect(screen.getByTestId('keep-awake-whose').textContent).toBe('This keeps this Mac awake.')
    expect(screen.getByTestId('keep-awake').getAttribute('aria-label')).toBe('Keep awake on this Mac: Awake (lid open only)')
    expect(screen.getByTestId('keep-awake-setup')).not.toBeNull()
  })

  it('guard: off Home, the window’s server keeps its own Keep awake', async () => {
    answerBoth()
    usePageViewStore.setState({ page: 'agents' })
    const menu = await openMenu()
    for (const c of h.get.mock.calls) expect((c[0] as ServerScope).isPrimary).toBe(true)
    expect(screen.getByTestId('keep-awake-label').textContent).toBe('Keep awake: waiting for agents')
    expect(menu.textContent).toContain('This keeps the host awake, not this laptop.')
    expect(screen.queryByTestId('keep-awake-whose')).toBeNull()
    expect(screen.queryByTestId('keep-awake-setup')).toBeNull()
  })

  it('guard: with the window on this computer, Home is the window’s own server (one entry, no second connection)', async () => {
    h.remote = false
    answerBoth()
    await openMenu()
    for (const c of h.get.mock.calls) expect((c[0] as ServerScope).isPrimary).toBe(true)
    expect(screen.queryByTestId('keep-awake-whose')).toBeNull()
  })

  const NOT_RUNNING: Array<[string, unknown]> = [
    ['no port file', new Error('daemon not reachable: read /home/alice/.k5/heartbeat.port: No such file or directory')],
    ['a refused connection', new TypeError('Failed to fetch')],
  ]
  for (const [name, err] of NOT_RUNNING) {
    it(`guard: ${name} means this computer runs no K5: the sentence, a working mug, and no controls`, async () => {
      h.get.mockRejectedValue(err)
      const menu = await openMenu()
      const mug = screen.getByTestId('keep-awake')
      expect(mug.getAttribute('data-state')).toBe('not-running')
      expect(mug.className).not.toMatch(/opacity-/)
      expect(screen.getByTestId('keep-awake-not-running').textContent).toBe(
        `${PRODUCT_NAME} isn't running on this Mac itself, so it can't be kept awake from here.`,
      )
      expect(menu.querySelectorAll('input, button, [role="radio"], [role="checkbox"]')).toHaveLength(0)
      // When it starts, opening the menu again reads it.
      h.get.mockResolvedValue({ keepAwake: THIS_COMPUTER })
      fireEvent.keyDown(document, { key: 'Escape' })
      await act(async () => {
        fireEvent.click(screen.getByTestId('keep-awake'))
      })
      expect(await screen.findByTestId('keep-awake-setup')).not.toBeNull()
    })
  }

  it('guard: off a Mac it says this computer', async () => {
    h.mac = false
    answerBoth()
    await openMenu()
    expect(screen.getByTestId('keep-awake-whose').textContent).toBe('This keeps this computer awake.')
    cleanup()
    resetKeepAwakeForTests()
    h.get.mockRejectedValue(new TypeError('Failed to fetch'))
    await openMenu()
    expect(screen.getByTestId('keep-awake-not-running').textContent).toBe(
      `${PRODUCT_NAME} isn't running on this computer itself, so it can't be kept awake from here.`,
    )
  })
})
