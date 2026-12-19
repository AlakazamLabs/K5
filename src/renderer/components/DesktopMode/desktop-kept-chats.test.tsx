// @vitest-environment jsdom
// Desktop mode and the kept chats (one layer under the first column's tabs,
// the stage), fail loud: turning Desktop mode on or off with kept chats (one
// shown, two parked) never loses or remounts one. The same DOM nodes before
// and after, each placed again: in Tabs mode the shown chat and the parked
// ones on the stage; in Desktop mode (no stage) the shown chat in its slot in
// the Chat window and the parked ones in the hidden host.
//
// A kept chat drawn in a window that isn't in front, or past the GPU cap,
// knows it (it is drawn outside the desktop's windows, so the slot carries
// both); outside a desktop both stay on; neither change remounts it.
//
// The two shapes below are what the room draws: Tabs mode, the first column
// with the Chat tab's slot (its only pane) and the stage; Desktop mode, the
// Chat window with the same tab's slot and no stage.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup } from '@testing-library/react'
import { useEffect, useLayoutEffect, useRef } from 'react'

const h = vi.hoisted(() => ({ mounts: {} as Record<string, number>, unmounts: { value: 0 } }))

vi.mock('@/lib/server-capabilities', () => ({ useServerSupports: () => true, serverSupports: () => true }))
vi.mock('@/stores/active', async () => {
  const { create } = await import('zustand')
  return { useActiveStore: create(() => ({ activeProjectIds: new Set(['p1', 'p2', 'p3']) })) }
})
vi.mock('@/stores/projects', async () => {
  const { create } = await import('zustand')
  return { useProjectsStore: create(() => ({ projects: [] as Array<{ id: string; path: string; manuallyActive: number }> })) }
})
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@/components/AgentPane/AgentChatPane', async () => {
  const { useDesktopGlSlot, useIsFrontWindow } = await import('@/contexts/TabVisibilityContext')
  return {
    AgentChatPane: (props: { projectPath: string }) => {
      useEffect(() => {
        h.mounts[props.projectPath] = (h.mounts[props.projectPath] ?? 0) + 1
        return () => void (h.unmounts.value += 1)
      }, [props.projectPath])
      return <div data-agent-chat={props.projectPath} data-front={String(useIsFrontWindow())} data-gl={String(useDesktopGlSlot())} />
    },
  }
})

import { PinnedChatRetainer, PinnedChatSlot, PinnedChatStage } from '@/components/AgentPane/PinnedChatRetainer'
import { DesktopGlSlotContext, FrontWindowContext } from '@/contexts/TabVisibilityContext'
import { resetRetainedChatStore, useRetainedChatStore } from '@/stores/retained-chat'
import { useActiveStore } from '@/stores/active'
import { useProjectsStore } from '@/stores/projects'
import { renderInRoom, testRoom } from '@/test-utils/room'

// The window's own (primary) room: the retainer holds its chats.
const room = testRoom({ tabs: {}, projects: useProjectsStore as never, activeSet: useActiveStore as never })

class FakeResizeObserver {
  observe(): void {}
  unobserve(): void {}
  disconnect(): void {}
}

/** The Chat tab's slot, registered as `PinnedChatSlot` registers it. */
function ChatSlot({ projectId }: { projectId: string }): React.JSX.Element {
  const ref = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    const el = ref.current!
    const store = useRetainedChatStore.getState()
    store.registerSlot(projectId, el, 'chat')
    store.setSlotVisible(projectId, true, el)
    return () => useRetainedChatStore.getState().unregisterSlot(projectId, el)
  }, [projectId])
  return <div ref={ref} className="h-full w-full" data-pinned-chat-slot={projectId} data-pinned-chat-slot-kind="chat" />
}

function Room({ desktop }: { desktop: boolean }): React.JSX.Element {
  return desktop ? (
    <div data-desktop-window="chat">
      <div data-pane-solo="">
        <ChatSlot projectId="p1" />
      </div>
    </div>
  ) : (
    <div data-tab-group-index="0">
      <div data-pane-solo="">
        <ChatSlot projectId="p1" />
      </div>
      <PinnedChatStage />
    </div>
  )
}

function App({ desktop }: { desktop: boolean }): React.JSX.Element {
  return (
    <>
      <PinnedChatRetainer />
      <Room desktop={desktop} />
    </>
  )
}

const chat = (id: string): HTMLElement => document.querySelector(`[data-retained-chat="${id}"]`) as HTMLElement
const visit = (id: string): void => useRetainedChatStore.getState().recordVisit({ projectId: id, projectPath: `/ws/${id}`, agentName: `agent-${id}` })

beforeEach(() => {
  vi.stubGlobal('ResizeObserver', FakeResizeObserver)
  resetRetainedChatStore()
  h.mounts = {}
  h.unmounts.value = 0
})

afterEach(() => cleanup())

describe('Desktop mode with kept chats', () => {
  it('guard: turning it on and off keeps every kept chat (same nodes, no remount), each in its place', () => {
    const r = renderInRoom(room, <App desktop={false} />)
    act(() => {
      visit('p3')
      visit('p2')
      visit('p1')
    })
    const before = { p1: chat('p1'), p2: chat('p2'), p3: chat('p3') }
    const stage = (): HTMLElement => document.querySelector('[data-pinned-chat-stage]') as HTMLElement
    const host = (): HTMLElement => document.querySelector('[data-pinned-chat-hidden-host]') as HTMLElement
    for (const id of ['p1', 'p2', 'p3'] as const) expect(before[id].parentElement).toBe(stage())

    // On: no stage. The shown chat goes to its slot in the Chat window, the parked ones to the hidden host.
    r.rerender(<App desktop />)
    expect(stage()).toBeNull()
    expect(chat('p1')).toBe(before.p1)
    expect(chat('p1').parentElement?.getAttribute('data-pinned-chat-slot')).toBe('p1')
    expect(chat('p1').closest('[data-desktop-window]')).not.toBeNull()
    expect([chat('p2'), chat('p3')]).toEqual([before.p2, before.p3])
    expect(chat('p2').parentElement).toBe(host())
    expect(chat('p3').parentElement).toBe(host())

    // Off again: a new stage, and all three back on it.
    r.rerender(<App desktop={false} />)
    for (const id of ['p1', 'p2', 'p3'] as const) {
      expect(chat(id)).toBe(before[id])
      expect(chat(id).parentElement).toBe(stage())
    }
    expect(h.mounts).toEqual({ '/ws/p1': 1, '/ws/p2': 1, '/ws/p3': 1 })
    expect(h.unmounts.value).toBe(0)
  })

  it('guard: a kept chat in a window not in front (or past the GPU cap) knows it; outside a desktop both stay on; never remounted', () => {
    /** The Chat window, with the real slot, as the desktop draws it. */
    const Desk = ({ front, gl }: { front: boolean; gl: boolean }): React.JSX.Element => (
      <div data-desktop-window="chat">
        <FrontWindowContext.Provider value={front}>
          <DesktopGlSlotContext.Provider value={gl}>
            <PinnedChatSlot projectId="p1" agentName="agent-p1" projectPath="/ws/p1" />
          </DesktopGlSlotContext.Provider>
        </FrontWindowContext.Provider>
      </div>
    )
    const Tabs = (): React.JSX.Element => (
      <div data-tab-group-index="0">
        <PinnedChatSlot projectId="p1" agentName="agent-p1" projectPath="/ws/p1" />
      </div>
    )
    const pane = (): HTMLElement => document.querySelector('[data-agent-chat="/ws/p1"]') as HTMLElement
    const r = renderInRoom(room, <><PinnedChatRetainer /><Desk front={false} gl={false} /></>)
    expect(pane().dataset.front).toBe('false')
    expect(pane().dataset.gl).toBe('false')
    r.rerender(<><PinnedChatRetainer /><Desk front gl /></>)
    expect(pane().dataset.front).toBe('true')
    expect(pane().dataset.gl).toBe('true')
    r.rerender(<><PinnedChatRetainer /><Desk front={false} gl /></>)
    expect(pane().dataset.front).toBe('false')
    expect(pane().dataset.gl).toBe('true')
    r.rerender(<><PinnedChatRetainer /><Tabs /></>)
    expect(pane().dataset.front).toBe('true')
    expect(pane().dataset.gl).toBe('true')
    expect(h.mounts).toEqual({ '/ws/p1': 1 })
    expect(h.unmounts.value).toBe(0)
  })
})
