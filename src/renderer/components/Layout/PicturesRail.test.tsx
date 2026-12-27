// @vitest-environment jsdom
// The collapsed sidebar as pictures, wired (PicturesRail.tsx): what opens it
// (a rest, a press on its empty space, the keyboard, a drag) and what doesn't
// (a press on a picture, a dialog or a menu in the way), what closes it, and
// what it tells the rest of the app. Where things are drawn is
// pictures-rail.chromium.wktest.ts.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render } from '@testing-library/react'
import { forwardRef } from 'react'
import { createPortal } from 'react-dom'

const env = vi.hoisted(() => ({ front: true, modal: false, expand: vi.fn(), resizing: false }))
// K5's page taking the window's keys from a Browser page (peek-keys.ts).
const native = vi.hoisted(() => ({ calls: [] as string[] }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: async (cmd: string) => (native.calls.push(cmd), true) }))
vi.mock('./NavTile', () => ({
  NavTile: forwardRef<HTMLDivElement, React.HTMLAttributes<HTMLDivElement>>(function NavTile(props, ref) {
    return <div ref={ref} data-nav-tile="" {...props} />
  }),
}))
vi.mock('@/stores/sidebar', () => ({
  isSidebarResizing: () => env.resizing,
  useSidebarStore: Object.assign(() => undefined, { getState: () => ({ expand: env.expand }) }),
}))
vi.mock('@/stores/projects', async () => {
  const { create } = await import('zustand')
  return { useProjectsStore: create(() => ({ activeWorkspaceId: 'w1' as string | null, projects: [] })) }
})
vi.mock('@/lib/desktop-mode/on-screen', () => ({ useDesktopOnScreen: () => env.front }))
vi.mock('@/components/DesktopMode/DesktopOverview', async () => {
  const { create } = await import('zustand')
  return { useDesktopOverviewStore: create(() => ({ open: false })) }
})
vi.mock('@/lib/page-held', () => ({ pageHeld: () => env.modal, elementAt: () => null }))

import { PICTURES_RAIL_PX, PicturesRail } from './PicturesRail'
import { usePicturesRail } from './pictures-rail-context'
import { EDGE_CLOSE_MS, EDGE_DWELL_MS } from './edge-peek'
import GroupNameFlash from '@/components/Home/groups/GroupNameFlash'
import { claimBrowserOverlay, overlayClaims, resetBrowserOverlaysForTest } from '@/lib/browser-overlay'
import { useProjectsStore } from '@/stores/projects'

const picked = vi.fn()
function Side({ form }: { form: string }): React.JSX.Element {
  const rail = usePicturesRail()
  return (
    <div data-form={form} data-slim={String(rail?.slim)}>
      {['docs', 'atlas'].map((id) => (
        <div key={id} data-project-id={id}>
          <button type="button" data-agent-row="" onClick={() => picked(id)}>
            <span data-agent-row-avatar="" />
            {id}
          </button>
        </div>
      ))}
      <button type="button" data-plain="">
        Add
      </button>
    </div>
  )
}

function Rail({ fold = false, fromOpen = false }: { fold?: boolean; fromOpen?: boolean }): React.JSX.Element {
  return (
    <div>
      <PicturesRail width={260} fold={fold} fromOpen={fromOpen} aside={<i data-aside="" />}>
        {(slim) => <Side form={fold && !slim ? 'tiles' : 'list'} />}
      </PicturesRail>
      <main data-page="">page</main>
    </div>
  )
}

const rail = (): HTMLElement => document.querySelector('[data-pictures-rail]') as HTMLElement
const isOpen = (): boolean => rail().hasAttribute('data-rail-open')
const panel = (): HTMLElement => document.querySelector('[data-rail-panel]') as HTMLElement
const picture = (id: string): HTMLElement => document.querySelector(`[data-project-id="${id}"] button`) as HTMLElement
const wait = (ms: number): void => act(() => void vi.advanceTimersByTime(ms))
/** The pointer over `on` at x (a real move: it bubbles to the window). */
function move(on: Element, x: number, y = 300): void {
  act(() => void on.dispatchEvent(new MouseEvent('pointermove', { bubbles: true, clientX: x, clientY: y })))
}
function rest(on: Element = panel()): void {
  move(document.querySelector('[data-page]')!, 500)
  move(on, 30)
  wait(EDGE_DWELL_MS + 5)
}

beforeEach(() => {
  // Frames too: vitest leaves them real unless asked.
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date', 'performance', 'requestAnimationFrame', 'cancelAnimationFrame'] })
  Object.assign(env, { front: true, modal: false, resizing: false })
  env.expand.mockReset()
  picked.mockReset()
  native.calls = []
  useProjectsStore.setState({ activeWorkspaceId: 'w1' } as never)
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    const w = this.hasAttribute('data-pictures-rail') ? PICTURES_RAIL_PX : 0
    return { x: 0, y: 0, left: 0, top: 0, width: w, height: 800, right: w, bottom: 800, toJSON: () => ({}) } as DOMRect
  })
})
afterEach(() => {
  cleanup()
  resetBrowserOverlaysForTest()
  vi.restoreAllMocks()
  vi.useRealTimers()
})

describe('PicturesRail: sliding out', () => {
  it('guard: a landmark named Agents, one "Show sidebar" button that pins it open, slim until the pointer rests on it', () => {
    const r = render(<Rail />)
    expect(r.getByRole('navigation', { name: 'Agents' })).toBeTruthy()
    const buttons = r.getAllByRole('button', { name: 'Show sidebar' })
    expect(buttons).toHaveLength(1)
    expect(isOpen()).toBe(false)
    expect(document.querySelector('[data-form]')!.getAttribute('data-slim')).toBe('true')
    // Passing over it doesn't open it.
    move(document.querySelector('[data-page]')!, 500)
    move(panel(), 30)
    wait(EDGE_DWELL_MS - 20)
    move(document.querySelector('[data-page]')!, 200)
    wait(1000)
    expect(isOpen()).toBe(false)
    rest()
    expect(isOpen()).toBe(true)
    expect(document.querySelector('[data-form]')!.getAttribute('data-slim')).toBe('false')
    // Slid out, it is still the one button, in its place.
    expect(r.getAllByRole('button', { name: 'Show sidebar' })).toEqual(buttons)
    fireEvent.click(buttons[0])
    expect(env.expand).toHaveBeenCalledTimes(1)
  })

  it('guard: it goes a moment after the pointer leaves, and stays while the pointer is on it', () => {
    render(<Rail />)
    fireEvent.pointerEnter(panel())
    rest()
    move(panel(), 200)
    wait(2000)
    expect(isOpen()).toBe(true)
    fireEvent.pointerLeave(panel())
    move(document.querySelector('[data-page]')!, 500)
    wait(EDGE_CLOSE_MS - 20)
    expect(isOpen()).toBe(true)
    wait(40)
    expect(isOpen()).toBe(false)
  })

  it('guard: the page never moves: the slot keeps the rail\'s width and is raised only while it is over the page', () => {
    render(<Rail />)
    expect(rail().style.getPropertyValue('--rail-pictures-w')).toBe(`${PICTURES_RAIL_PX}px`)
    expect(rail().style.zIndex).toBe('')
    rest()
    expect(rail().style.getPropertyValue('--rail-pictures-w')).toBe(`${PICTURES_RAIL_PX}px`)
    expect(rail().style.zIndex).toBe('140')
  })

  it('guard: a press on a picture opens that agent; let go with the pointer resting there, the sidebar slides out, not before', () => {
    render(<Rail />)
    move(document.querySelector('[data-page]')!, 500)
    move(picture('atlas'), 30)
    fireEvent.pointerDown(picture('atlas'))
    // Not under a press.
    wait(1000)
    expect(isOpen()).toBe(false)
    fireEvent.pointerUp(picture('atlas'))
    fireEvent.click(picture('atlas'))
    expect(picked).toHaveBeenCalledWith('atlas')
    expect(isOpen()).toBe(false)
    wait(EDGE_DWELL_MS + 5)
    expect(isOpen()).toBe(true)
  })

  it('guard: slid out, a mouse pick leaves it open, several in turn; focus on the row does not hold it once the pointer has left', () => {
    render(<Rail />)
    rest()
    fireEvent.pointerEnter(panel(), { pointerType: 'mouse' })
    for (const id of ['docs', 'atlas']) {
      act(() => picture(id).focus())
      fireEvent.click(picture(id))
      wait(EDGE_CLOSE_MS * 4)
      expect(isOpen(), id).toBe(true)
    }
    fireEvent.pointerLeave(panel(), { pointerType: 'mouse' })
    move(document.querySelector('[data-page]')!, 500)
    wait(EDGE_CLOSE_MS - 20)
    expect(isOpen()).toBe(true)
    wait(40)
    expect(isOpen()).toBe(false)
  })

  it('guard: an agent opened some other way closes it, unless the pointer rests on it', () => {
    render(<Rail />)
    rest()
    act(() => useProjectsStore.setState({ activeWorkspaceId: 'w2' } as never))
    expect(isOpen()).toBe(true)
    move(document.querySelector('[data-page]')!, 500)
    act(() => useProjectsStore.setState({ activeWorkspaceId: 'w3' } as never))
    expect(isOpen()).toBe(false)
  })

  it('guard: without hovering: a press on the empty rail slides it out, a press on the page closes it', () => {
    render(<Rail />)
    fireEvent.click(panel())
    expect(isOpen()).toBe(true)
    wait(5000)
    expect(isOpen()).toBe(true)
    fireEvent.pointerDown(document.querySelector('[data-page]')!)
    expect(isOpen()).toBe(false)
  })

  it('guard: a drag and drop touching it slides it out', () => {
    render(<Rail />)
    fireEvent.dragEnter(panel(), { clientX: 30, clientY: 300 })
    wait(EDGE_DWELL_MS + 5)
    expect(isOpen()).toBe(true)
  })

  it('guard: it stays slim under a dialog, under a menu over it, and while another page is in front', () => {
    const r = render(<Rail />)
    env.modal = true
    rest()
    fireEvent.click(panel())
    expect(isOpen()).toBe(false)
    env.modal = false
    const menu = claimBrowserOverlay({ kind: 'menu', area: 'fullscreen' })
    rest()
    expect(isOpen()).toBe(false)
    menu.release()
    env.front = false
    r.rerender(<Rail />)
    rest()
    expect(isOpen()).toBe(false)
    env.front = true
    r.rerender(<Rail />)
    rest()
    expect(isOpen()).toBe(true)
    env.front = false
    r.rerender(<Rail />)
    expect(isOpen()).toBe(false)
  })

  it('guard: a menu opened from it holds it open', () => {
    render(<Rail />)
    rest()
    let menu: ReturnType<typeof claimBrowserOverlay>
    act(() => void (menu = claimBrowserOverlay({ kind: 'menu', area: { x: 0, y: 0, width: 10, height: 10 } })))
    move(document.querySelector('[data-page]')!, 500)
    wait(2000)
    expect(isOpen()).toBe(true)
    act(() => menu.release())
    wait(EDGE_CLOSE_MS + 20)
    expect(isOpen()).toBe(false)
  })
})

describe('PicturesRail: the keyboard', () => {
  const key = (el: HTMLElement): void => {
    const real = el.matches.bind(el)
    el.matches = ((sel: string) => (sel === ':focus-visible' ? true : real(sel))) as typeof el.matches
    act(() => el.focus())
  }

  it('guard: focus coming in slides it out; Esc puts it back, focus still on the picture and not opening it again', async () => {
    render(<Rail />)
    key(picture('atlas'))
    expect(isOpen()).toBe(true)
    wait(3000)
    expect(isOpen()).toBe(true)
    fireEvent.keyDown(window, { key: 'Escape' })
    await act(async () => {})
    expect(isOpen()).toBe(false)
    expect(document.activeElement).toBe(picture('atlas'))
    wait(1000)
    expect(isOpen()).toBe(false)
  })

  it('guard: a press that focuses a picture (no focus ring) does not slide it out', () => {
    render(<Rail />)
    const el = picture('atlas')
    const real = el.matches.bind(el)
    el.matches = ((sel: string) => (sel === ':focus-visible' ? false : real(sel))) as typeof el.matches
    act(() => el.focus())
    expect(isOpen()).toBe(false)
  })
})

describe('PicturesRail: tiles', () => {
  it('guard: slim is the list, slid out the tiles; the still copy is unseen by a screen reader and goes', async () => {
    const animate = vi.fn(() => ({ finished: Promise.resolve(), cancel: () => {} }))
    ;(HTMLElement.prototype as unknown as { animate: unknown }).animate = animate
    try {
      render(<Rail fold />)
      expect(document.querySelector('[data-form]')!.getAttribute('data-form')).toBe('list')
      rest()
      expect(document.querySelector('[data-rail-inner]:not([data-picture-flight-still]) [data-form]')!.getAttribute('data-form')).toBe('tiles')
      await act(async () => {})
      expect(animate).toHaveBeenCalled()
      await act(async () => {
        await Promise.resolve()
        await Promise.resolve()
        await Promise.resolve()
      })
      expect(document.querySelector('[data-picture-flight]')).toBeNull()
      expect(document.querySelectorAll('[data-picture-flying]')).toHaveLength(0)
    } finally {
      delete (HTMLElement.prototype as unknown as { animate?: unknown }).animate
    }
  })
})

/** Motions that never end by themselves (a window whose frames stopped). */
async function withStuckMotions(run: (cancelled: () => number) => Promise<void>): Promise<void> {
  let cancelled = 0
  ;(HTMLElement.prototype as unknown as { animate: unknown }).animate = () => ({ finished: new Promise(() => {}), cancel: () => cancelled++ })
  try {
    await run(() => cancelled)
  } finally {
    cleanup()
    delete (HTMLElement.prototype as unknown as { animate?: unknown }).animate
  }
}

describe('PicturesRail: a dialog it opened', () => {
  it('guard: slim, a press in the dialog is the dialog\'s; one on a picture starts no drag', () => {
    const down = vi.fn()
    render(
      <PicturesRail width={260} fold={false}>
        {() => (
          <div>
            <i data-in-rail="" onMouseDown={down} />
            {createPortal(<i data-in-dialog="" onMouseDown={down} />, document.body)}
          </div>
        )}
      </PicturesRail>,
    )
    fireEvent.mouseDown(document.querySelector('[data-in-rail]')!)
    expect(down).not.toHaveBeenCalled()
    fireEvent.mouseDown(document.querySelector('[data-in-dialog]')!)
    expect(down).toHaveBeenCalledTimes(1)
  })
})

describe('PicturesRail: it always settles', () => {
  const flight = (): Element | null => document.querySelector('[data-picture-flight]')

  it("guard: the tiles' move never ends: the fallback lands it, nothing is left over the sidebar", async () => {
    await withStuckMotions(async (cancelled) => {
      render(<Rail fold />)
      rest()
      await act(async () => {})
      expect(flight()).not.toBeNull()
      wait(1100)
      expect(rail().hasAttribute('data-rail-moving')).toBe(false)
      expect(flight()).toBeNull()
      expect(document.querySelectorAll('[data-picture-flying]')).toHaveLength(0)
      expect(cancelled()).toBeGreaterThan(0)
    })
  })

  it('guard: tiles switched off on the way: it lands at once', async () => {
    await withStuckMotions(async () => {
      const r = render(<Rail fold />)
      rest()
      await act(async () => {})
      expect(flight()).not.toBeNull()
      r.rerender(<Rail />)
      expect(flight()).toBeNull()
      expect(rail().hasAttribute('data-rail-moving')).toBe(false)
      expect(isOpen()).toBe(true)
    })
  })

  it('guard: with reduced motion it lets go of the page the moment it closes', () => {
    vi.stubGlobal('matchMedia', (q: string) => ({ matches: q.includes('reduce'), media: q, addEventListener: () => {}, removeEventListener: () => {}, addListener: () => {}, removeListener: () => {} }))
    try {
      render(<Rail />)
      rest()
      expect(overlayClaims()).toHaveLength(1)
      fireEvent.pointerDown(document.querySelector('[data-page]')!)
      expect(isOpen()).toBe(false)
      expect(overlayClaims()).toHaveLength(0)
      expect(rail().style.zIndex).toBe('')
    } finally {
      cleanup()
      vi.unstubAllGlobals()
    }
  })

  it("guard: the group's name shown after a switch doesn't stop it sliding out", () => {
    const page = (id: string): React.JSX.Element => (
      <div>
        <PicturesRail width={260} fold={false} aside={<GroupNameFlash id={id} name="Bakery" />}>
          {() => <Side form="list" />}
        </PicturesRail>
        <main data-page="">page</main>
      </div>
    )
    const r = render(page('a'))
    r.rerender(page('b'))
    expect(document.querySelector('[data-group-name-flash]')).not.toBeNull()
    expect(overlayClaims()).toHaveLength(1)
    rest()
    expect(isOpen()).toBe(true)
  })
})

describe('PicturesRail: what it tells the app', () => {
  it('guard: slid out it is claimed over Browser pages; slim, not, once it has settled', () => {
    render(<Rail />)
    expect(overlayClaims()).toHaveLength(0)
    rest()
    expect(overlayClaims().map((c) => c.kind)).toEqual(['popover'])
    fireEvent.pointerDown(document.querySelector('[data-page]')!)
    expect(isOpen()).toBe(false)
    // Sliding back: still drawn over the page.
    expect(overlayClaims()).toHaveLength(1)
    wait(1100)
    expect(overlayClaims()).toHaveLength(0)
    rest()
    cleanup()
    expect(overlayClaims()).toHaveLength(0)
  })

  it('guard: just collapsed: drawn open first, then it folds; at start it is slim at once', () => {
    render(<Rail fromOpen />)
    expect(isOpen()).toBe(true)
    wait(20)
    expect(isOpen()).toBe(false)
    cleanup()
    render(<Rail />)
    expect(isOpen()).toBe(false)
  })

  it('guard: what is drawn beside it shows only while it is slim', () => {
    render(<Rail />)
    expect(document.querySelector('[data-aside]')).not.toBeNull()
    rest()
    expect(document.querySelector('[data-aside]')).toBeNull()
  })
})

describe('PicturesRail: the keys over a live Browser page', () => {
  const taken = (): number => native.calls.filter((c) => c === 'ui_webview_make_first_responder').length

  it('guard: slid out under a resting pointer it takes no keys from the page; pressed, it takes them once per opening', async () => {
    render(<Rail />)
    rest()
    expect(isOpen()).toBe(true)
    expect(taken()).toBe(0)
    act(() => {
      fireEvent.pointerDown(panel())
      fireEvent.pointerDown(panel())
    })
    await act(async () => {
      await Promise.resolve()
    })
    expect(taken()).toBe(1)
  })
})
