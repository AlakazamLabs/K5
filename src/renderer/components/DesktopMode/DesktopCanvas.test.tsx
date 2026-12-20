// @vitest-environment jsdom
// Desktop mode's canvas: an empty desktop, labelled for assistive tech,
// that attaches the workspace's shared layout (by server, project and
// workspace, on the project's folder) while it shows and detaches after.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'

const scope = { id: 'primary' }
const h = vi.hoisted(() => ({ layoutKey: 'p-website:w-1' as string | null }))
vi.mock('@/components/Room/RoomContext', () => ({
  useRoom: () => ({ key: 'room-website', scope }),
  useRoomTabs: (sel: (s: { activeWorkspaceKey: string | null }) => unknown) => sel({ activeWorkspaceKey: h.layoutKey }),
  useRoomProjects: (sel: (p: Array<{ id: string; path: string }>) => unknown) => sel([{ id: 'p-website', path: '/w/website' }]),
}))
const detach = vi.fn()
const attach = vi.fn((..._a: unknown[]) => detach)
vi.mock('@/stores/desktop-mode', async (orig) => ({ ...(await orig<typeof import('@/stores/desktop-mode')>()), attachDesktop: (...a: unknown[]) => attach(...a) }))

// The window layer reports two windows drawn.
vi.mock('./DesktopWindows', async () => {
  const { useEffect } = await import('react')
  return {
    DesktopWindows: ({ onCount }: { onCount?: (n: number) => void }) => {
      useEffect(() => onCount?.(2), [onCount])
      return <div data-testid="windows" />
    },
  }
})

import { DesktopCanvas, splitLayoutKey } from './DesktopCanvas'

afterEach(() => {
  cleanup()
  h.layoutKey = 'p-website:w-1'
})

describe('DesktopCanvas', () => {
  it('guard: attaches the workspace layout while it shows, and detaches', () => {
    const { getByRole, unmount } = render(<DesktopCanvas cwd="/w/website" />)
    expect(getByRole('region', { name: 'Desktop' }).getAttribute('data-desktop-key')).toBe('primary|p-website:w-1')
    expect(attach).toHaveBeenCalledWith(scope, 'p-website', 'w-1', '/w/website')
    unmount()
    expect(detach).toHaveBeenCalledTimes(1)
  })

  it('guard: with no workspace any more, the empty desktop says so again (the last count does not stay)', () => {
    const { container, rerender } = render(<DesktopCanvas cwd="/w/website" />)
    expect(container.querySelector('[data-desktop-empty]')).toBeNull()
    h.layoutKey = null
    rerender(<DesktopCanvas cwd="/w/website" />)
    expect(container.querySelector('[data-desktop-empty]')).toBeTruthy()
  })

  it('splits a layout key at its first colon', () => {
    expect(splitLayoutKey('p-1:w-1')).toEqual({ projectId: 'p-1', workspaceId: 'w-1' })
    expect(splitLayoutKey('p-1:w:x')).toEqual({ projectId: 'p-1', workspaceId: 'w:x' })
    expect(splitLayoutKey(':w')).toBeNull()
    expect(splitLayoutKey('p:')).toBeNull()
  })
})
