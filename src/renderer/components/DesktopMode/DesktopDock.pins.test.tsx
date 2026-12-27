// @vitest-environment jsdom
// The App Bar's two sides: the pinned apps and + on the left, whatever else
// has a window on the right of the divider for as long as it has one; the
// right-click menus; and a click on a pinned app without a window.

import { act, cleanup, fireEvent, render } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { create } from 'zustand'

const h = vi.hoisted(() => ({
  runPlusPick: vi.fn(async () => {}),
  makeNewFile: vi.fn(() => new Promise<void>(() => {})),
  writes: true,
  cores: null as unknown,
  changes: 'clean',
  mobile: true,
  ws: 'primary',
  asked: 0,
  wait: null as null | Promise<never>,
  coresAsked: false,
  changed: null as null | (() => void),
  toast: vi.fn(),
}))
vi.mock('@/components/PlusMenu/plus-menu-actions', () => ({ runPlusPick: h.runPlusPick, plusGates: () => ({ canSandbox: false, mobile: h.mobile, desktop: false }) }))
vi.mock('@/components/PlusMenu/useNewFiles', async (real) => ({
  ...(await real<typeof import('@/components/PlusMenu/useNewFiles')>()),
  makeNewFile: h.makeNewFile,
  roomWritesFiles: () => h.writes,
  kindAvailable: () => true,
}))
vi.mock('@/components/PlusMenu/usePlusMenu', async () => {
  const { createPortal } = await import('react-dom')
  return { usePlusMenu: () => ({ toggle: async () => {}, isOpen: false, controls: undefined, panel: createPortal(<div data-fake-panel="" />, document.body) }) }
})
vi.mock('@/components/Settings/sections/useDocCoreSwitches', () => ({ useDocCoreSwitches: (_s: unknown, o: { enabled: boolean }) => ((h.coresAsked = o.enabled), { data: o.enabled ? h.cores : null, loadError: null }) }))
vi.mock('@/stores/git-changes', () => ({ cachedChangesMenuState: () => undefined, probeChangesMenuState: async () => (h.asked++, h.wait ? await h.wait : h.changes), onChangesAt: (_s: unknown, _p: string, fn: () => void) => ((h.changed = fn), () => (h.changed = null)) }))
vi.mock('@/stores/toast', () => ({ useToastStore: { getState: () => ({ addToast: h.toast }) } }))
vi.mock('./useDesktopSessions', () => ({ useDesktopSessions: () => ({ hiddenIds: new Set() }) }))
vi.mock('./useDockChatNeedsYou', () => ({ useDockChatNeedsYou: () => false }))

import { DesktopDock, dockAppMenuItems } from './DesktopDock'
import { useContextMenuStore } from '@/stores/context-menu'
import { reloadAppBarPinsForTests } from '@/stores/app-bar-pins'
import { setDesktopDockActions } from '@/lib/desktop-mode/dock-actions'
import { useConnectHostStore } from '@/stores/connect-host'
import { emptyDesktopState, type DesktopState } from '@/lib/desktop-mode/types'

type FakeTab = { id: string; title: string; type: string; filePath?: string }
const file = (id: string, name: string): FakeTab => ({ id, title: name, type: 'file-viewer', filePath: `/ws/${name}` })
const live = (t: FakeTab): object => ({ id: t.id, title: t.title, isSystemAgent: false, mosaicTree: null, paneGroups: new Map([['g', { items: [{ type: t.type, data: { filePath: t.filePath } }], activeItemIndex: 0 }]]) })

const activate = vi.fn()
const minimiseAll = vi.fn()
const onKeepShown = vi.fn()

/** The bar over a desktop: `tabs` are open, `min` minimised, the rest wait. */
function bar(first: FakeTab[], opts: { readOnly?: boolean; open?: string[]; min?: string[]; dockPinned?: boolean; onEscape?: () => void } = {}) {
  const tabs = create(() => ({ tabs: first.map(live), extraGroups: [], activeTabId: first[0]?.id ?? null, activeGroupIndex: 0, activeWorkspaceKey: 'p:w' }))
  Object.assign(tabs, { room: { isDisposed: () => false, onDisposed: () => () => {} } })
  const scope = { id: 'primary', hostKey: 'local', connectionKey: 'local', isRemote: false, connectHost: () => null, label: 'this computer', serverSupports: () => true }
  const room = { key: 'primary', isPrimary: true, readOnly: opts.readOnly ?? false, roomId: () => h.ws, cwd: () => '/ws', scope, tabs } as never
  const place = (ids: string[], min: boolean): DesktopState['windows'] => Object.fromEntries(ids.map((id) => [id, { r: [0, 0, 0.5, 0.5], ...(min ? { min: true } : {}) }])) as never
  const at = (open: string[], min: string[]): DesktopState => ({ ...emptyDesktopState(), dockPinned: opts.dockPinned ?? false, windows: { ...place(open, false), ...place(min, true) } })
  const dockRef = { current: null }
  const el = (state: DesktopState, storeKey = 'primary|p:w'): React.JSX.Element => <DesktopDock {...{ room, storeKey, state, shown: true, motion: 'none', dockRef, onKeepShown, onMenu: () => {}, onEscape: opts.onEscape ?? (() => {}) }} />
  const view = render(el(at(opts.open ?? first.map((t) => t.id), opts.min ?? [])))
  const c = view.container
  const side = (s: string): string[] => Array.from(c.querySelectorAll(`[data-dock-side="${s}"] [data-dock-app]`)).map((b) => b.getAttribute('data-dock-app')!)
  return {
    c,
    scope,
    /** Another workspace, or the same drawn again. */
    go: (storeKey?: string) => view.rerender(el(at(opts.open ?? first.map((t) => t.id), opts.min ?? []), storeKey)),
    leave: () => view.unmount(),
    sides: () => [side('pinned'), side('temporary')],
    divider: () => c.querySelector('[data-dock-sep]') !== null,
    app: (kind: string) => c.querySelector<HTMLButtonElement>(`[data-dock-app="${kind}"]`)!,
    set: (next: FakeTab[]) => act(() => tabs.setState({ tabs: next.map(live) as never })),
    state: (open: string[], min: string[]) => view.rerender(el(at(open, min))),
    menu: async (target: Element): Promise<string[]> => {
      await act(async () => void fireEvent.contextMenu(target))
      return useContextMenuStore.getState().items.map((i) => (i.type === 'separator' ? '-' : i.label))
    },
    pick: (label: string) => act(async () => useContextMenuStore.getState().selectItem(useContextMenuStore.getState().items.find((i) => i.label === label)!.id)),
  }
}
const START = ['chat', 'terminal', 'browser', 'files']

beforeEach(() => {
  localStorage.clear()
  reloadAppBarPinsForTests()
  Object.assign(h, { writes: true, cores: null, changes: 'clean', mobile: true, ws: 'primary', asked: 0, wait: null, changed: null })
  vi.clearAllMocks()
  setDesktopDockActions({ activate, minimiseAll, showWindow: vi.fn() })
})
afterEach(() => {
  act(() => useContextMenuStore.getState().close())
  cleanup()
  setDesktopDockActions(null)
})

describe('what stands in the bar', () => {
  it('guard: pinned, +, divider, then the others; nothing else: no divider', () => {
    const b = bar([file('s', 'Q1.pptx'), file('d', 'pier.dxf')])
    expect(b.sides()).toEqual([START, ['doc:dxf', 'doc:pptx']])
    const order = Array.from(b.c.querySelectorAll('[data-dock-app], [data-dock-plus], [data-dock-sep]')).map((e) => e.getAttribute('data-dock-app') ?? (e.hasAttribute('data-dock-plus') ? '+' : '|'))
    expect(order).toEqual([...START, '+', '|', 'doc:dxf', 'doc:pptx'])
    b.set([])
    expect([b.sides(), b.divider()]).toEqual([[START, []], false])
    expect(b.c.querySelector('[data-dock-pin]')).toBe(null)
  })

  it('guard: a temporary app stays while a window of it is open, minimised or in the background, and goes with the last one', () => {
    const [one, two] = [file('s', 'a.pptx'), file('s2', 'b.pptx')]
    const b = bar([one, two])
    b.state([], ['s', 's2'])
    expect(b.sides()[1]).toEqual(['doc:pptx'])
    b.state([], [])
    expect(b.sides()[1]).toEqual(['doc:pptx'])
    b.set([two])
    expect(b.sides()[1]).toEqual(['doc:pptx'])
    b.set([])
    expect(b.sides()[1]).toEqual([])
  })

  it('guard: a file renamed to another type goes to that type\'s app', () => {
    const b = bar([file('s', 'plan.md')])
    expect(b.sides()[1]).toEqual(['doc:markdown'])
    b.set([file('s', 'plan.dxf')])
    expect(b.sides()[1]).toEqual(['doc:dxf'])
  })

  it('guard: the mark under an icon only with a window', () => {
    const b = bar([{ id: 't', title: 'build', type: 'terminal' }], { min: ['t'], open: [] })
    expect(b.app('terminal').querySelector('[data-dock-run]')).not.toBe(null)
    expect(b.app('files').querySelector('[data-dock-run]')).toBe(null)
    expect(b.app('files').getAttribute('aria-label')).toBe('Files')
  })

  it('guard: the mark is hollow while every window is minimised, solid with one open; the words say it too', () => {
    const b = bar([file('s', 'a.pptx'), file('s2', 'b.pptx')], { open: [], min: ['s', 's2'] })
    const mark = (): string | null => b.app('doc:pptx').querySelector('[data-dock-run]')!.getAttribute('data-dock-run')
    expect([mark(), b.app('doc:pptx').getAttribute('aria-label')]).toEqual(['minimised', 'Slides: 2 windows, minimised'])
    b.state(['s'], ['s2'])
    expect([mark(), b.app('doc:pptx').title]).toEqual(['', 'Slides: 2 windows, 1 minimised'])
  })

  it('guard: a view-only room: no +, and no pinned app without a window', () => {
    const b = bar([{ id: 't', title: 'build', type: 'terminal' }, file('s', 'a.pptx')], { readOnly: true })
    expect([b.sides(), b.c.querySelector('[data-dock-plus]')]).toEqual([[['terminal'], ['doc:pptx']], null])
    // Nothing on the left: nothing to divide.
    b.set([file('s', 'a.pptx')])
    expect([b.sides(), b.divider()]).toEqual([[[], ['doc:pptx']], false])
  })
})

describe('the right side, too narrow for all', () => {
  it('guard: the keyboard on an icon brings it in as a whole, with room for its ring, from either end', () => {
    const b = bar([file('d', 'pier.dxf'), file('s', 'Q1.pptx')])
    const box = b.c.querySelector<HTMLElement>('[data-dock-temporary]')!
    box.getBoundingClientRect = () => new DOMRect(100, 0, 200, 50)
    b.app('doc:pptx').getBoundingClientRect = () => new DOMRect(290, 0, 28, 28)
    b.app('doc:dxf').getBoundingClientRect = () => new DOMRect(80, 0, 28, 28)
    box.scrollLeft = 100
    act(() => b.app('doc:pptx').focus())
    expect(box.scrollLeft).toBe(100 + 18 + 30)
    act(() => b.app('doc:dxf').focus())
    expect(box.scrollLeft).toBe(148 - (20 + 30))
  })
})

describe('the app in front', () => {
  it('guard: is brought into sight in another workspace too, and when a pinned app appears', () => {
    localStorage.setItem('k2.appBarPins.v1', JSON.stringify({ 'local\n': ['chat', 'mobile'] }))
    reloadAppBarPinsForTests()
    h.mobile = false
    const b = bar([file('s', 'Q1.pptx')])
    const box = b.c.querySelector<HTMLElement>('[data-dock-temporary]')!
    box.getBoundingClientRect = () => new DOMRect(100, 0, 200, 50)
    b.app('doc:pptx').getBoundingClientRect = () => new DOMRect(290, 0, 28, 28)
    const moved = (what: () => void): boolean => {
      box.scrollLeft = 0
      act(what)
      return box.scrollLeft > 0
    }
    expect(moved(() => b.go())).toBe(false)
    expect(moved(() => b.go('primary|p:other'))).toBe(true)
    h.mobile = true
    expect([moved(() => b.go('primary|p:other')), b.sides()[0]]).toEqual([true, ['chat', 'mobile']])
  })
})

describe('right-click', () => {
  it('guard: no windows and nothing to pin: no divider under the name', () => {
    const items = dockAppMenuItems({ kind: 'files', windows: [], open: 0, minimised: 0, background: 0 }, { keepShown: false, pin: null })
    expect(items.map((i) => i.type ?? i.label)).toEqual(['heading', 'Keep the App Bar shown'])
  })

  it('guard: temporary: its windows, Pin in App Bar, Minimise all, and last whether the bar stays shown', async () => {
    const b = bar([file('s', 'Q1.pptx')])
    expect(await b.menu(b.app('doc:pptx'))).toEqual(['Slides', 'Q1.pptx', '-', 'Pin in App Bar', 'Minimise all', '-', 'Keep the App Bar shown'])
    await b.pick('Pin in App Bar')
    expect([b.sides(), b.divider()]).toEqual([[[...START, 'doc:pptx'], []], false])
    b.set([])
    expect(b.sides()[0]).toContain('doc:pptx')
  })

  it('guard: pinned: Unpin; with windows it moves to the right, without it goes; no Minimise all without windows', async () => {
    const b = bar([{ id: 't', title: 'build', type: 'terminal' }])
    expect(await b.menu(b.app('terminal'))).toEqual(['Terminal', 'build', '-', 'Unpin from App Bar', 'Minimise all', '-', 'Keep the App Bar shown'])
    await b.pick('Unpin from App Bar')
    expect(b.sides()).toEqual([['chat', 'browser', 'files'], ['terminal']])
    expect(await b.menu(b.app('files'))).toEqual(['Files', 'Unpin from App Bar', '-', 'Keep the App Bar shown'])
    await b.pick('Unpin from App Bar')
    expect(b.sides()).toEqual([['chat', 'browser'], ['terminal']])
  })

  it('guard: any other file isn\'t offered to be pinned', async () => {
    const b = bar([file('p', 'photo.png')])
    expect(await b.menu(b.app('file'))).toEqual(['Editor', 'photo.png', '-', 'Minimise all', '-', 'Keep the App Bar shown'])
  })

  it('guard: on the empty space and the divider only whether the bar stays shown, with its tick', async () => {
    const b = bar([file('s', 'Q1.pptx')], { dockPinned: true })
    for (const at of ['[data-desktop-dock]', '[data-dock-sep]']) {
      expect(await b.menu(b.c.querySelector(at)!)).toEqual(['Keep the App Bar shown'])
      expect(useContextMenuStore.getState().items[0].checked).toBe(true)
      await b.pick('Keep the App Bar shown')
    }
    expect(onKeepShown.mock.calls).toEqual([[false], [false]])
    // The + panel is no part of the bar.
    act(() => useContextMenuStore.getState().close())
    await act(async () => void fireEvent.contextMenu(document.querySelector('[data-fake-panel]')!))
    expect(useContextMenuStore.getState().isOpen).toBe(false)
  })
})

describe('its menu', () => {
  const open = (): boolean => useContextMenuStore.getState().isOpen
  const frame = (): Promise<void> => act(async () => void (await new Promise((r) => requestAnimationFrame(r))))

  it('guard: goes when the workspace, the server or the bar does, and nothing it offered is done; another menu stays', async () => {
    const b = bar([file('s', 'Q1.pptx')])
    await b.menu(b.app('doc:pptx'))
    act(() => b.go('primary|p:other'))
    expect(open()).toBe(false)
    await b.menu(b.app('doc:pptx'))
    act(() => {
      b.scope.connectionKey = 'pier.example.test:443'
      useConnectHostStore.setState((s) => ({ sessionEpoch: s.sessionEpoch + 1 }))
    })
    expect(open()).toBe(false)
    await b.menu(b.app('doc:pptx'))
    act(() => b.leave())
    expect(open()).toBe(false)
    await act(async () => {})
    expect([minimiseAll.mock.calls, onKeepShown.mock.calls]).toEqual([[], []])
    const c = bar([])
    act(() => void useContextMenuStore.getState().show(1, 1, [{ id: 'x', label: 'x' }]))
    act(() => c.go('primary|p:third'))
    expect(open()).toBe(true)
  })

  it('guard: opened from the keyboard, a pick gives focus back to its app, so Esc still reaches the bar', async () => {
    const onEscape = vi.fn()
    const b = bar([file('s', 'Q1.pptx'), { id: 't', title: 'build', type: 'terminal' }], { onEscape })
    for (const [kind, label] of [['doc:pptx', 'Minimise all'], ['terminal', 'Unpin from App Bar'], ['files', 'Unpin from App Bar']] as const) {
      act(() => b.app(kind).focus())
      await b.menu(b.app(kind))
      act(() => (document.activeElement as HTMLElement).blur())
      await b.pick(label)
      await frame()
      // Its own icon, on the other side too; gone: the first one.
      expect(document.activeElement!.getAttribute('data-dock-app'), label).toBe(kind === 'files' ? 'chat' : kind)
      fireEvent.keyDown(document.activeElement!, { key: 'Escape' })
    }
    expect(onEscape).toHaveBeenCalledTimes(3)
  })

  it('guard: focus that went somewhere else stays there, and a menu by the pointer moves none', async () => {
    const b = bar([file('s', 'Q1.pptx')])
    await b.menu(b.app('doc:pptx'))
    await b.pick('Minimise all')
    await frame()
    expect(document.activeElement).toBe(document.body)
    const field = document.body.appendChild(document.createElement('input'))
    act(() => b.app('doc:pptx').focus())
    await b.menu(b.app('doc:pptx'))
    act(() => field.focus())
    await b.pick('Minimise all')
    await frame()
    expect(document.activeElement).toBe(field)
    field.remove()
  })
})

describe('a click on a pinned app without a window', () => {
  const pin = (...kinds: string[]): void => {
    localStorage.setItem('k2.appBarPins.v1', JSON.stringify({ 'local\n': kinds }))
    reloadAppBarPinsForTests()
  }

  it('guard: opens a new one as the + does; with a window it brings that up', () => {
    pin('terminal', 'files', 'design')
    const b = bar([])
    for (const kind of ['terminal', 'files', 'design']) fireEvent.click(b.app(kind))
    expect(h.runPlusPick.mock.calls.map((c) => (c as unknown as [unknown, string, { group: number; cwd: string }]).slice(1, 3))).toMatchObject([
      ['terminal', { group: 0, cwd: '/ws' }],
      ['app:files', { group: 0 }],
      ['design', { group: 0 }],
    ])
    expect(activate).not.toHaveBeenCalled()
    b.set([{ id: 't', title: 'build', type: 'terminal' }])
    fireEvent.click(b.app('terminal'))
    expect([activate.mock.calls.length, h.runPlusPick.mock.calls.length]).toEqual([1, 3])
  })

  it('guard: a file type makes one new file of that type, also when pressed twice', () => {
    pin('doc:markdown')
    const b = bar([])
    fireEvent.click(b.app('doc:markdown'))
    fireEvent.click(b.app('doc:markdown'))
    expect(h.makeNewFile.mock.calls.map((c) => (c as unknown as [unknown, { id: string }])[1].id)).toEqual(['markdown'])
  })

  it('guard: a slow new file in one workspace holds up none in another', () => {
    pin('doc:markdown')
    const b = bar([])
    fireEvent.click(b.app('doc:markdown'))
    h.ws = 'another'
    b.go('primary|p:other')
    fireEvent.click(b.app('doc:markdown'))
    fireEvent.click(b.app('doc:markdown'))
    expect(h.makeNewFile).toHaveBeenCalledTimes(2)
  })

  it('guard: where no files are written, the cores aren\'t asked about', () => {
    pin('doc:pptx')
    bar([])
    expect(h.coresAsked).toBe(true)
    cleanup()
    h.writes = false
    bar([])
    expect(h.coresAsked).toBe(false)
  })

  it('guard: off on this server: grey with the + menu\'s words, and a click asks again; no editor for it, or no files here: not shown', () => {
    pin('doc:pptx', 'doc:markdown')
    const core = (on: boolean) => ({ canChange: true, cores: [{ id: 'slides', on, types: [] }] })
    h.cores = core(false)
    const b = bar([])
    const slides = b.app('doc:pptx')
    expect([slides.getAttribute('aria-disabled'), slides.title, slides.getAttribute('aria-label')]).toEqual(['true', 'Slides is off on this server.', 'Slides is off on this server.'])
    fireEvent.click(slides)
    expect(h.makeNewFile).toHaveBeenCalledTimes(1)
    cleanup()
    h.cores = { canChange: true, cores: [] }
    expect(bar([]).sides()[0]).toEqual(['doc:markdown'])
    cleanup()
    h.writes = false
    expect(bar([]).sides()[0]).toEqual([])
    // Hidden here, still pinned: with a window it is there.
    cleanup()
    expect(bar([file('s', 'a.pptx')]).sides()).toEqual([['doc:pptx'], []])
  })

  it('guard: Changes says why there is nothing to open, and opens where there is', async () => {
    pin('changes')
    const b = bar([])
    await act(async () => {})
    expect([b.app('changes').getAttribute('aria-disabled'), b.app('changes').getAttribute('aria-label')]).toEqual(['true', 'Changes: No changes to review'])
    fireEvent.click(b.app('changes'))
    await act(async () => {})
    expect([h.toast.mock.calls, h.runPlusPick.mock.calls]).toEqual([[['No changes to review', 'info']], []])
    cleanup()
    h.changes = 'changes'
    const c = bar([])
    await act(async () => {})
    fireEvent.click(c.app('changes'))
    expect(h.runPlusPick).toHaveBeenCalledTimes(1)
  })

  it('guard: Changes asks again when pressed grey, and opens if there is something now, once', async () => {
    pin('changes')
    const b = bar([])
    await act(async () => {})
    h.changes = 'changes'
    fireEvent.click(b.app('changes'))
    fireEvent.click(b.app('changes'))
    await act(async () => {})
    expect([h.toast.mock.calls.length, h.runPlusPick.mock.calls.length]).toEqual([0, 1])
    expect(b.app('changes').getAttribute('aria-disabled')).toBe(null)
  })

  it('guard: a slow answer about Changes in one workspace holds up no press in another', async () => {
    pin('changes')
    const b = bar([])
    await act(async () => {})
    h.wait = new Promise(() => {})
    fireEvent.click(b.app('changes'))
    h.wait = null
    h.ws = 'another'
    h.changes = 'changes'
    b.go('primary|p:other')
    fireEvent.click(b.app('changes'))
    fireEvent.click(b.app('changes'))
    await act(async () => {})
    expect(h.runPlusPick).toHaveBeenCalledTimes(1)
  })

  it('guard: pressed grey, then the window went elsewhere: nothing opens there', async () => {
    pin('changes')
    const b = bar([])
    await act(async () => {})
    h.changes = 'changes'
    fireEvent.click(b.app('changes'))
    h.ws = 'another'
    await act(async () => {})
    expect([h.toast.mock.calls.length, h.runPlusPick.mock.calls.length]).toEqual([0, 0])
  })

  it('guard: while the bar stays shown Changes follows the workspace, and another server is asked anew', async () => {
    pin('changes')
    const b = bar([])
    await act(async () => {})
    const grey = (): string | null => b.app('changes').getAttribute('aria-disabled')
    expect(grey()).toBe('true')
    h.changes = 'changes'
    await act(async () => h.changed!())
    expect(grey()).toBe(null)
    // Another server, the same folder: its own answer.
    h.changes = 'clean'
    const before = h.asked
    await act(async () => {
      b.scope.connectionKey = 'pier.example.test:443'
      useConnectHostStore.setState((s) => ({ sessionEpoch: s.sessionEpoch + 1 }))
    })
    expect([h.asked > before, grey()]).toEqual([true, 'true'])
  })

  it('guard: Mobile isn\'t shown where the server has no device', () => {
    pin('mobile')
    expect(bar([]).sides()[0]).toEqual(['mobile'])
    cleanup()
    h.mobile = false
    expect(bar([]).sides()[0]).toEqual([])
  })
})
