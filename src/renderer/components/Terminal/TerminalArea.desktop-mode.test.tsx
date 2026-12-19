// @vitest-environment jsdom
// Desktop mode (0363) in the room, fail loud: the room draws the desktop in
// place of its columns, inside the same `[data-room-key]` focus wrapper and
// with the same shortcuts hook (no early return); with the mode off the
// columns and the launch bar are today's; flipping it keeps the wrapper.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'

const shortcuts = vi.fn()
const tabsState = {
  splitCount: 1,
  activeGroupIndex: 0,
  setActiveGroup: () => {},
  activeWorkspaceKey: 'p-website:w-1',
  tabs: [],
  extraGroups: [],
  activeTabId: null,
}
vi.mock('@/components/Room/RoomContext', () => ({
  useRoom: () => ({ key: 'room-website', isPrimary: true, scope: { id: 'primary' } }),
  useRoomTabs: (sel: (s: typeof tabsState) => unknown) => sel(tabsState),
}))
vi.mock('@/hooks/useTerminalShortcuts', () => ({ useTerminalShortcuts: (...a: unknown[]) => shortcuts(...a) }))
vi.mock('@/hooks/useResolvedAgentCommand', () => ({ useRoomResolvedAgentCommand: () => null }))
vi.mock('./backgroundTabs', () => ({ useBackgroundTabLoad: () => () => true }))
vi.mock('./TabBodies', () => ({ TabBodies: () => null }))
vi.mock('@/components/TabBar/TabBar', () => ({ TabBar: () => <div data-testid="tab-bar" /> }))
vi.mock('@/components/PresetsBar/PresetsBar', () => ({ PresetsBar: () => <div data-testid="presets" /> }))
vi.mock('@/components/KeySymbol', () => ({ KeyCombo: () => null }))
vi.mock('@/components/SessionsPane/SessionsInThreadController', () => ({ SessionsInThreadController: () => null }))
vi.mock('@/components/SessionsPane/useSessionsBody', () => ({ useSessionsBody: () => ({ bodyTabId: null, swappedTabId: null, swap: null }) }))
vi.mock('@/components/SessionsPane/SessionsDock', () => ({ SessionsDock: () => null }))
vi.mock('@/lib/sessions-in-thread', () => ({ chatTabIdOf: () => null }))
vi.mock('@/lib/browser-overlay', () => ({ beginBrowserMotion: () => () => {} }))
vi.mock('@/lib/column-sizes', () => ({ readColumnFlexes: (_k: unknown, n: number) => Array(n).fill(1), writeColumnFlexes: () => {} }))
vi.mock('@/kessel/server-scope', async (orig) => ({ ...(await orig<typeof import('@/kessel/server-scope')>()), scopedKey: (_s: unknown, k: string) => k }))
vi.mock('@/components/AgentPane/PinnedChatRetainer', () => ({ PinnedChatStage: () => <div data-testid="chat-stage" /> }))
vi.mock('@/components/DesktopMode/DesktopCanvas', () => ({ DesktopCanvas: () => <div data-testid="desktop-canvas" /> }))

import { TerminalArea } from './TerminalArea'
import { DesktopModeActiveContext } from '@/components/DesktopMode/desktop-mode-context'

function room(on: boolean): React.JSX.Element {
  return (
    <DesktopModeActiveContext.Provider value={on}>
      <TerminalArea cwd="/w/website" />
    </DesktopModeActiveContext.Provider>
  )
}

afterEach(() => {
  cleanup()
  shortcuts.mockClear()
})

describe('TerminalArea with Desktop mode', () => {
  it('guard: off draws the launch bar and the columns, no desktop', () => {
    const { container, getByTestId, queryByTestId } = render(room(false))
    expect(getByTestId('presets')).toBeTruthy()
    expect(container.querySelector('[data-tab-group-index="0"]')).toBeTruthy()
    // The kept chats' stage lives in the first column (Tabs mode only).
    expect(container.querySelector('[data-tab-group-index="0"] [data-testid="chat-stage"]')).toBeTruthy()
    expect(queryByTestId('desktop-canvas')).toBeNull()
  })

  it('guard: on draws the desktop inside the same focus wrapper, with the shortcuts hook', () => {
    const { container, getByTestId, queryByTestId } = render(room(true))
    const wrapper = container.querySelector('[data-room-key="room-website"]')!
    expect(wrapper.contains(getByTestId('desktop-canvas'))).toBe(true)
    expect(queryByTestId('presets')).toBeNull()
    expect(container.querySelector('[data-tab-group-index]')).toBeNull()
    expect(queryByTestId('chat-stage')).toBeNull()
    expect(shortcuts).toHaveBeenCalledWith(expect.objectContaining({ key: 'room-website' }), '/w/website')
  })

  it('flipping keeps the focus wrapper element', () => {
    const r = render(room(false))
    const before = r.container.querySelector('[data-room-key]')
    r.rerender(room(true))
    expect(r.container.querySelector('[data-room-key]')).toBe(before)
    r.rerender(room(false))
    expect(r.container.querySelector('[data-room-key]')).toBe(before)
  })
})
