// @vitest-environment jsdom
//
// A re-auth keeps the server's App (and its Browser pages) mounted under the
// sign-in screen (ConnectionGate's keep-mounted branch). The screen covers the
// window, so it claims it: a Browser page under it gives way (frozen, then
// hidden; on macOS a still page under K2) and comes back once the screen goes.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { useRef } from 'react'

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => (cmd === 'connect_hosts_read' ? '[]' : null)),
}))
vi.mock('./TopBar/GateChrome', () => ({ default: () => <div data-testid="gate-chrome" /> }))

import { RemoteSignIn } from './RemoteSignIn'
import { __resetConnectHostStoreForTests, type ConnectHost } from '@/stores/connect-host'
import { __resetAutoSignInForTests } from '@/lib/auto-sign-in'
import { freezesInUnderlay } from '@/lib/page-layers'
import { overlayClaims, resetBrowserOverlaysForTest, useBrowserCovered } from '@/lib/browser-overlay'

const host: ConnectHost = {
  id: 'alpha', label: 'alpha', hostname: 'alpha.example.test', username: 'alice', port: 443, secure: true, token: '', remember: false, lastConnectedAt: null,
}

/** A Browser pane's dock, open in the room, as BrowserPane asks about it. */
let covered: boolean | null = null
function Dock(): React.JSX.Element {
  const ref = useRef<HTMLDivElement>(null)
  covered = useBrowserCovered(ref, freezesInUnderlay)
  return <div ref={ref} data-testid="dock" />
}

beforeEach(() => {
  __resetConnectHostStoreForTests()
  __resetAutoSignInForTests()
  localStorage.clear()
  vi.stubGlobal('fetch', vi.fn(async (url: string) => { throw new Error(`unexpected fetch: ${url}`) }))
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(
    () => ({ x: 300, y: 60, left: 300, top: 60, width: 800, height: 600, right: 1100, bottom: 660, toJSON: () => ({}) }) as DOMRect,
  )
})

afterEach(() => {
  cleanup()
  resetBrowserOverlaysForTest()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

describe('guard: the sign-in screen over a mounted App hides its Browser pages', () => {
  it('claims the whole window while it shows, and gives it back when it goes', () => {
    const view = render(<><Dock /></>)
    expect(covered).toBe(false)
    view.rerender(<><Dock /><RemoteSignIn host={host} swap /></>)
    expect(overlayClaims().some((c) => c.area === 'fullscreen' && c.kind === 'modal')).toBe(true)
    expect(covered).toBe(true)
    view.rerender(<><Dock /></>)
    expect(overlayClaims()).toEqual([])
    expect(covered).toBe(false)
  })
})
