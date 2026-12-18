// @vitest-environment jsdom
// Desktop mode's canvas (slice 1): an empty desktop, labelled for assistive
// tech, that loads the workspace's shared layout by server and layout key.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'

vi.mock('@/components/Room/RoomContext', () => ({
  useRoom: () => ({ key: 'room-website', scope: { id: 'primary' } }),
  useRoomTabs: (sel: (s: { activeWorkspaceKey: string | null }) => unknown) => sel({ activeWorkspaceKey: 'p-website:w-1' }),
}))

import { DesktopCanvas } from './DesktopCanvas'
import { memoryDesktopBackend, setDesktopBackend, useDesktopModeStore } from '@/stores/desktop-mode'
import { emptyDesktopState } from '@/lib/desktop-mode/types'

afterEach(() => {
  cleanup()
  setDesktopBackend(memoryDesktopBackend())
  useDesktopModeStore.setState({ desktops: {} })
})

describe('DesktopCanvas', () => {
  it('guard: loads the workspace layout by server and layout key', async () => {
    const load = vi.fn(async () => ({ state: { ...emptyDesktopState(), dockPinned: true }, revision: 2 }))
    setDesktopBackend({ load, apply: async () => ({ state: emptyDesktopState(), revision: 0 }) })
    const { getByRole } = render(<DesktopCanvas cwd="/w/website" />)
    expect(getByRole('region', { name: 'Desktop' }).getAttribute('data-desktop-key')).toBe('primary|p-website:w-1')
    await vi.waitFor(() => expect(useDesktopModeStore.getState().desktops['primary|p-website:w-1']?.revision).toBe(2))
    expect(load).toHaveBeenCalledWith('primary|p-website:w-1')
  })
})
