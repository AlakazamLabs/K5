// @vitest-environment jsdom
// The sign-in screen over an open dialog, through the real ConnectionGate: whose keys are they?

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => {
  // Stores evaluated on import fetch at once; nothing here reaches a network.
  globalThis.fetch = (async () => new Response('{}', { status: 200 })) as typeof fetch
  return {
    app: { mounts: 0, onRender: (): unknown => undefined },
    role: 'member',
    closed: 0,
    sent: 0,
    whoamis: 0,
    logins: 0,
  }
})

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async () => null),
}))
vi.mock('@tauri-apps/api/app', () => ({ getVersion: async () => '9.9.9' }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({ label: 'main' }),
}))
vi.mock('@/components/TopBar/GateChrome', () => ({ default: () => null }))
vi.mock('@/App', async () => {
  const React = await import('react')
  const { AccessSheet: Sheet } = await import('@/components/Settings/sections/AccessDialogs')
  function App(): React.JSX.Element {
    h.app.onRender()
    React.useEffect(() => {
      h.app.mounts += 1
    }, [])
    return (
      <Sheet title="Show KEY" onClose={() => { h.closed += 1 }} testId="page-dialog" footer={<button type="submit" form="page-form">Confirm</button>}>
        <form id="page-form" onSubmit={(e) => { e.preventDefault(); h.sent += 1 }}>
          <input type="password" data-testid="page-field" autoFocus />
        </form>
      </Sheet>
    )
  }
  // The DM call ring layer: it mounts beside the App, so the gate screen has it.
  return { default: App, HomeRoomsHost: () => null, ZenHost: () => null, CallRingHost: () => <div data-testid="call-ring-host" /> }
})

import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { ConnectionGate } from './ConnectionGate'
import { commandHeld } from '@/lib/dialog-keys'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

const R: ConnectHost = {
  id: 'id-r', label: 'Review', hostname: 'review.k2.dev', port: 443, secure: true,
  username: 'reviewer', token: 'tok-r', remember: false, lastConnectedAt: null,
} as ConnectHost

const READY = JSON.stringify({ version: '9.9.9', protocol: 1, phase: 'ready', detail: '' })

beforeEach(() => {
  h.app.mounts = 0
  h.role = 'member'
  h.closed = 0
  h.sent = 0
  h.whoamis = 0
  h.logins = 0
  sessionStorage.clear()
  Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => 'visible' })
  vi.stubGlobal('fetch', async (input: RequestInfo | URL) => {
    const url = String(input)
    if (url.includes('/boot-status')) return new Response(READY, { status: 200 })
    if (url.includes('/cli/auth/whoami')) {
      h.whoamis += 1
      return new Response(
        JSON.stringify({ username: 'reviewer', owner: false, role: h.role, voiceChatOnly: h.role === 'voice_chat', mustChangePassword: false }),
        { status: 200 },
      )
    }
    if (url.includes('/cli/auth/login')) {
      h.logins += 1
      return new Response('{}', { status: 500 })
    }
    return new Response(JSON.stringify({ error: 'role_required', required: 'member', role: h.role }), { status: 403 })
  })
  useConnectHostStore.setState({
    hosts: [R],
    activeHost: R,
    recovery: { kind: 'connected' },
    hydrateFromDisk: async () => undefined,
  } as never)
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.unstubAllGlobals()
  useConnectHostStore.setState({ activeHost: 'local', hosts: [], pendingSignIn: null, recovery: { kind: 'connected' } } as never)
})


/** The dialog has the cursor and typed text; then the sign-in screen comes up over it. */
async function signInOver(): Promise<{ field: HTMLInputElement; mine: (el: Element | null) => boolean }> {
  render(<ConnectionGate />)
  const field = (await screen.findByTestId('page-field', {}, { timeout: 8_000 })) as HTMLInputElement
  field.focus()
  fireEvent.change(field, { target: { value: 'pw-1' } })
  act(() => useConnectHostStore.setState({ pendingSignIn: { ...R, token: '' } } as never))
  await waitFor(() => expect(document.querySelectorAll('input[type="password"]').length).toBe(2))
  await act(async () => { await new Promise((r) => setTimeout(r, 200)) })
  const dialog = screen.getByTestId('page-dialog')
  return { field, mine: (el) => dialog.contains(el) }
}

it('the cursor is on the sign-in screen, not in the dialog under it', async () => {
  const { mine } = await signInOver()
  expect(mine(document.activeElement)).toBe(false)
  expect(document.activeElement?.tagName).toBe('INPUT')
}, 20_000)

it('Tab stays on the sign-in screen', async () => {
  const { mine } = await signInOver()
  const seen: boolean[] = []
  for (let i = 0; i < 12; i++) {
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Tab', code: 'Tab' })
    seen.push(mine(document.activeElement))
  }
  expect(seen).not.toContain(true)
}, 20_000)

it('Escape and Enter there do nothing to the dialog, and nothing under it is pressed or read out', async () => {
  const { field } = await signInOver()
  for (const key of ['Escape', 'Enter']) fireEvent.keyDown(document.activeElement ?? document.body, { key, code: key })
  await act(async () => { await new Promise((r) => setTimeout(r, 50)) })
  expect([h.closed, h.sent]).toEqual([0, 0])
  expect(field.closest('[inert]')).not.toBeNull()
  expect(document.activeElement?.closest('[inert]')).toBeNull()
  expect(commandHeld()).toBe(true)
}, 20_000)

it('what opens under it meanwhile waits too', async () => {
  await signInOver()
  const late = document.createElement('div')
  document.body.appendChild(late)
  await act(async () => { await new Promise((r) => setTimeout(r, 20)) })
  expect(late.hasAttribute('inert')).toBe(true)
  late.remove()
}, 20_000)

it('gone again: the dialog is back with the cursor in it, its password field empty', async () => {
  const { field } = await signInOver()
  expect(field.value).toBe('')
  act(() => useConnectHostStore.setState({ pendingSignIn: null } as never))
  await waitFor(() => expect(document.querySelector('[data-under-sign-in], [inert]')).toBeNull())
  expect(field.isConnected).toBe(true)
  expect(document.activeElement).toBe(field)
  fireEvent.keyDown(field, { key: 'Escape', code: 'Escape' })
  expect(h.closed).toBe(1)
}, 20_000)
