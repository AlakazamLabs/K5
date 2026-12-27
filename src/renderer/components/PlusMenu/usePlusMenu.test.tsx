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
import { primaryRoom } from '@/stores/room'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { usePlusMenu } from './usePlusMenu'
import { closePlusMenu } from './plus-menu-open'

const realFetch = usePresetsStore.getState().fetchPresets

function Plus({ onOpenChange }: { onOpenChange: (open: boolean) => void }): React.JSX.Element {
  const plus = usePlusMenu({ room: primaryRoom(), target: () => ({ group: 0, cwd: '/ws' }), onOpenChange })
  return (
    <>
      <button type="button" aria-label="New tab" data-plus-test="" onClick={(e) => void plus.toggle(e)}>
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
})
