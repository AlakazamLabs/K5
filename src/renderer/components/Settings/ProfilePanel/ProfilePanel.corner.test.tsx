// @vitest-environment jsdom
// The profile panel's corner: the × stays put, a page's bar begins below it.
// (Where it stands and where the bar begins, in pixels: measured in a real
// browser; jsdom has no layout.)

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
// Bars that always show and take 15px.
vi.mock('@/lib/scroll-bar-width', async (orig) => ({ ...(await orig<typeof import('@/lib/scroll-bar-width')>()), scrollBarWidth: () => 15 }))
// No server answers here (each row's own tests are ServerProfiles.test.tsx).
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(() => new Promise(() => {})),
  daemonCliPost: vi.fn(() => new Promise(() => {})),
}))
// A page added the way a later slice adds one: a line in pages-computer.ts
// (its real pages have their own test, client-preferences.test.tsx).
vi.mock('./pages-computer', () => ({
  COMPUTER_PAGES: [
    {
      id: 'test-computer',
      group: 'device',
      label: 'Test computer',
      page: () => <div data-testid="test-computer-page">Computer page</div>,
    },
  ],
}))
// Profile's rows have their own tests (YourProfileSection.test.tsx).
// Home Server has its own tests (ServerProfiles.test.tsx).
vi.mock('./pages/OwnProfilePage', () => ({ default: () => <div data-testid="own-profile-stub" /> }))
vi.mock('../sections/K2ConnectSection', async (orig) => ({
  ...(await orig<typeof import('../sections/K2ConnectSection')>()),
  K2ConnectSection: ({ panel }: { panel?: string }) => <div data-testid="k2-connect-stub" data-panel={panel} />,
}))

import { cleanup, render, renderHook, screen, configure } from '@testing-library/react'
// The panel's pages load lazily; a busy test node can take over a second
// to resolve the first one (the AgentChatPane and PdfTab tests do the same).
configure({ asyncUtilTimeout: 5_000 })
import ProfilePanel from './ProfilePanel'
import { ProfilePanelContext, usePaneEdgeScroll, type ProfilePanelActions } from './profile-panel-context'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const host = (id: string, label: string): ConnectHost =>
  ({ id, label, hostname: `${id}.example.com`, port: 443, secure: true }) as ConnectHost

const calls = { close: vi.fn(), server: vi.fn() }

function open(initialPage?: string): void {
  render(
    <ProfilePanel serverName="This computer" onClose={calls.close} onOpenServerSettings={calls.server} initialPage={initialPage} />,
  )
}


beforeEach(() => {
  calls.close.mockReset()
  calls.server.mockReset()
  useConnectHostStore.setState({ hosts: [host('h-beta', 'beta'), host('h-alpha', 'alpha')], activeHost: 'local' })
})

afterEach(() => {
  cleanup()
})

describe('the panel’s corner ×', () => {
  it('guard: stays in the corner when bars take room: nothing moves it by the bar’s width', () => {
    open('test-computer')
    const slot = screen.getByTestId('profile-panel-close').closest('[data-k2-dialog-close-slot]') as HTMLElement
    expect(slot.style.right).toBe('')
    expect(slot.className).toContain('right-2')
    expect(slot.className).toContain('top-2')
  })

  it('guard: a page scrolls in the scroller whose bar begins below the ×', async () => {
    open('test-computer')
    await screen.findByTestId('test-computer-page')
    const scroller = screen.getByTestId('test-computer-page').closest('.overflow-y-auto') as HTMLElement
    expect(scroller.classList.contains('pane-edge-scroll')).toBe(true)
  })

  it('guard: a page Settings shows too has the mark in the panel only', () => {
    const actions: ProfilePanelActions = { serverName: '', close: vi.fn(), openServerSettings: vi.fn(), onStepBack: () => () => undefined }
    const inPanel = renderHook(() => usePaneEdgeScroll(), {
      wrapper: ({ children }) => <ProfilePanelContext.Provider value={actions}>{children}</ProfilePanelContext.Provider>,
    })
    expect(inPanel.result.current.trim()).toBe('pane-edge-scroll')
    expect(renderHook(() => usePaneEdgeScroll()).result.current).toBe('')
  })
})
