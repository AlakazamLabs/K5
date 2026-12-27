// @vitest-environment jsdom
// Opening the + panel: a presets load that comes back after a close (or a
// later open) opens nothing stale, and a + that goes away while open says the
// panel closed.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async () => () => {}),
}))
vi.mock('@/lib/daemon-cli', async () => {
  const actual = await vi.importActual<typeof import('@/lib/daemon-cli')>('@/lib/daemon-cli')
  return { ...actual, daemonCliGet: vi.fn(async () => new Promise(() => {})), daemonCliPost: vi.fn(async () => ({})) }
})

import { act, cleanup, fireEvent } from '@testing-library/react'
import { usePresetsStore } from '@/stores/presets'
import { useTabsStore } from '@/stores/tabs'
import { primaryRoom, type Room } from '@/stores/room'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { usePlusMenu } from './usePlusMenu'
import { useContextMenuStore } from '@/stores/context-menu'
import { setLocalFlag } from '@/lib/editor/local-flag'
import { NEW_PLUS_MENU_KEY } from './old-plus-list'
import { closePlusMenu } from './plus-menu-open'

const realFetch = usePresetsStore.getState().fetchPresets

function Plus({ onOpenChange, room, label = 'New tab' }: { onOpenChange: (open: boolean) => void; room?: Room; label?: string }): React.JSX.Element {
  const plus = usePlusMenu({ room: room ?? primaryRoom(), target: () => ({ group: 0, cwd: '/ws' }), onOpenChange })
  return (
    <>
      <button type="button" aria-label={label} data-plus-test="" onClick={(e) => void plus.toggle(e)}>
        +
      </button>
      {plus.panel}
    </>
  )
}

const panel = (): Element | null => document.querySelector('[data-plus-menu]')
const click = async (): Promise<void> => {
  await act(async () => {
    fireEvent.click(document.querySelector('[data-plus-test]')!)
  })
}

let release: () => void

beforeEach(() => {
  usePresetsStore.setState({
    presets: [],
    presetsLoaded: false,
    fetchPresets: vi.fn(
      () =>
        new Promise<void>((r) => {
          release = r
        }),
    ),
  })
})

afterEach(() => {
  act(() => closePlusMenu())
  cleanup()
  usePresetsStore.setState({ presets: [], fetchPresets: realFetch })
})

describe('usePlusMenu', () => {
  it('guard: closed while the presets load, the load coming back opens nothing', async () => {
    const changes: boolean[] = []
    renderInPrimaryRoom(<Plus onOpenChange={(o) => changes.push(o)} />)
    await click()
    const first = release
    await click()
    expect(changes).toEqual([true, false])
    await act(async () => {
      first()
    })
    expect(panel()).toBeNull()
  })

  it('guard: closed and opened again while the first load is out: one panel, from the second open', async () => {
    renderInPrimaryRoom(<Plus onOpenChange={() => {}} />)
    await click()
    const first = release
    await click()
    await click()
    const second = release
    await act(async () => {
      first()
    })
    // The first load is stale: still waiting for the second.
    expect(panel()).toBeNull()
    await act(async () => {
      second()
    })
    expect(document.querySelectorAll('[data-plus-menu]')).toHaveLength(1)
  })

  it('guard: the + going away while open says the panel closed', async () => {
    const changes: boolean[] = []
    const view = renderInPrimaryRoom(<Plus onOpenChange={(o) => changes.push(o)} />)
    await click()
    expect(changes).toEqual([true])
    view.unmount()
    expect(changes).toEqual([true, false])
  })

  it('guard: the window went to another workspace while the presets loaded: it opens nothing, and says it closed', async () => {
    act(() => useTabsStore.setState({ activeProjectId: 'p', activeWorkspaceId: 'w' }))
    const changes: boolean[] = []
    renderInPrimaryRoom(<Plus onOpenChange={(o) => changes.push(o)} />)
    await click()
    act(() => useTabsStore.setState({ activeWorkspaceId: 'other' }))
    // Not even for a moment.
    let seen = false
    const watch = new MutationObserver((records) => {
      for (const r of records)
        for (const n of r.addedNodes) if (n instanceof Element && (n.matches('[data-plus-menu]') || n.querySelector('[data-plus-menu]'))) seen = true
    })
    watch.observe(document.body, { childList: true, subtree: true })
    await act(async () => release())
    watch.disconnect()
    expect(seen).toBe(false)
    expect(panel()).toBeNull()
    expect(changes).toEqual([true, false])
    act(() => useTabsStore.setState({ activeProjectId: null, activeWorkspaceId: null }))
  })

  it('guard: the window went to another workspace while the presets load: it says closed at once', async () => {
    act(() => useTabsStore.setState({ activeProjectId: 'p', activeWorkspaceId: 'w' }))
    const changes: boolean[] = []
    renderInPrimaryRoom(<Plus onOpenChange={(o) => changes.push(o)} />)
    await click()
    act(() => useTabsStore.setState({ activeWorkspaceId: 'other' }))
    expect(changes).toEqual([true, false])
    await act(async () => release())
    expect(panel()).toBeNull()
    expect(changes).toEqual([true, false])
    act(() => useTabsStore.setState({ activeProjectId: null, activeWorkspaceId: null }))
  })

  it('guard: another room for the same + with the list as before: the list closes', async () => {
    usePresetsStore.setState({ presetsLoaded: true })
    setLocalFlag(NEW_PLUS_MENU_KEY, false, true)
    try {
      const first = primaryRoom()
      const { rerender } = renderInPrimaryRoom(<Plus room={first} onOpenChange={() => {}} />)
      await click()
      await vi.waitFor(() => expect(useContextMenuStore.getState().isOpen).toBe(true))
      rerender(<Plus room={{ ...first }} onOpenChange={() => {}} />)
      await act(async () => {})
      expect(useContextMenuStore.getState().isOpen).toBe(false)
    } finally {
      setLocalFlag(NEW_PLUS_MENU_KEY, true, true)
    }
  })

  it('guard: another room for the same +: the open panel closes', async () => {
    usePresetsStore.setState({ presetsLoaded: true })
    const changes: boolean[] = []
    const first = primaryRoom()
    const { rerender } = renderInPrimaryRoom(<Plus room={first} onOpenChange={(o) => changes.push(o)} />)
    await click()
    expect(panel()).not.toBeNull()
    rerender(<Plus room={{ ...first }} onOpenChange={(o) => changes.push(o)} />)
    await act(async () => {})
    expect(panel()).toBeNull()
    expect(changes).toEqual([true, false])
  })

  it('guard: the list is named by the + that opened it', async () => {
    usePresetsStore.setState({ presetsLoaded: true })
    renderInPrimaryRoom(<Plus label="Open a window" onOpenChange={() => {}} />)
    await click()
    expect(document.querySelector('[data-plus-menu] [role="listbox"]')!.getAttribute('aria-label')).toBe('Open a window')
  })
})
