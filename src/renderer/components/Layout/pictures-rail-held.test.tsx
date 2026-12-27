// @vitest-environment jsdom
// The collapsed sidebar as pictures (PicturesRail.tsx) and what keeps it
// from sliding out, through the real rule (lib/page-held.ts): a modal
// dialog someone can see, something over the page, the pointer in a
// popover or menu. A popover that stays open somewhere and covers nothing
// (a tour callout, the call popover, Usage, Keep awake) doesn't.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render } from '@testing-library/react'
import { forwardRef } from 'react'

const env = vi.hoisted(() => ({ front: true, expand: vi.fn(), resizing: false }))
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

import { PICTURES_RAIL_PX, PicturesRail } from './PicturesRail'
import { usePicturesRail } from './pictures-rail-context'
import { EDGE_DWELL_MS } from './edge-peek'
import { resetBrowserOverlaysForTest } from '@/lib/browser-overlay'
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
  Object.assign(env, { front: true, resizing: false })
  env.expand.mockReset()
  picked.mockReset()
  native.calls = []
  useProjectsStore.setState({ activeWorkspaceId: 'w1' } as never)
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    // Something the test opened on the page: drawn, in the window.
    if (this.closest('[data-test-extra]')) {
      const b = this.getAttribute('data-test-box') ? JSON.parse(this.getAttribute('data-test-box')!) : { left: 400, top: 100, width: 300, height: 200 }
      return { x: b.left, y: b.top, left: b.left, top: b.top, width: b.width, height: b.height, right: b.left + b.width, bottom: b.top + b.height, toJSON: () => ({}) } as DOMRect
    }
    const w = this.hasAttribute('data-pictures-rail') ? PICTURES_RAIL_PX : 0
    return { x: 0, y: 0, left: 0, top: 0, width: w, height: 800, right: w, bottom: 800, toJSON: () => ({}) } as DOMRect
  })
})
afterEach(() => {
  cleanup()
  document.querySelectorAll('[data-test-extra]').forEach((el) => el.remove())
  resetBrowserOverlaysForTest()
  vi.restoreAllMocks()
  vi.useRealTimers()
})


/** Something open on the page, as the app draws it. */
function shown(role: string, label: string, attrs: Record<string, string> = {}): HTMLElement {
  const el = document.createElement('div')
  el.setAttribute('data-test-extra', '')
  el.setAttribute('role', role)
  el.setAttribute('aria-label', label)
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v)
  el.innerHTML = '<button type="button">inside</button>'
  document.body.appendChild(el)
  return el
}

/** The ways to bring it: a rest on the pictures, a press on their empty space. */
function opensBy(way: 'hover' | 'press'): boolean {
  if (way === 'hover') rest()
  else act(() => void fireEvent.click(panel()))
  return isOpen()
}

const WAYS = ['hover', 'press'] as const

const STAYING: Array<[string, () => HTMLElement]> = [
  ['a tour callout', () => shown('dialog', 'Step 2 of 8: your agents are here')],
  ['the call popover', () => shown('dialog', 'Call in website')],
  ['Usage', () => shown('dialog', 'Subscription usage', { 'data-testid': 'subscription-usage-menu' })],
  ['Keep awake', () => shown('dialog', 'Keep awake', { 'data-testid': 'keep-awake-menu' })],
]

describe('the pictures rail: what keeps it from sliding out', () => {
  for (const [what, open] of STAYING) {
    for (const way of WAYS) {
      it(`guard: ${what} open elsewhere doesn't keep it in (${way})`, () => {
        open()
        render(<Rail />)
        expect(opensBy(way)).toBe(true)
      })
    }
  }

  for (const way of WAYS) {
    it(`guard: a modal dialog keeps it in (${way})`, () => {
      shown('dialog', 'Delete this agent?', { 'aria-modal': 'true' })
      render(<Rail />)
      expect(opensBy(way)).toBe(false)
    })
  }

  it('guard: a modal dialog nobody can see (inert, faded out, off screen) doesn\'t keep it in', () => {
    const a = shown('dialog', 'One', { 'aria-modal': 'true', inert: '' })
    const b = shown('dialog', 'Two', { 'aria-modal': 'true' })
    b.style.opacity = '0'
    shown('dialog', 'Three', { 'aria-modal': 'true', 'data-test-box': JSON.stringify({ left: -2000, top: 0, width: 300, height: 200 }) })
    expect(a).toBeTruthy()
    render(<Rail />)
    expect(opensBy('hover')).toBe(true)
  })

  it('guard: the pointer inside a popover over the rail keeps it in', () => {
    const pop = shown('dialog', 'Keep awake')
    const inside = pop.querySelector('button')!
    const at = vi.fn((): Element | null => inside)
    Object.defineProperty(document, 'elementFromPoint', { configurable: true, value: at })
    render(<Rail />)
    expect(opensBy('hover')).toBe(false)
    expect(at).toHaveBeenCalled()
    delete (document as { elementFromPoint?: unknown }).elementFromPoint
  })
})
