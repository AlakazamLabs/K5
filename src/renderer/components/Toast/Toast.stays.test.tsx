// @vitest-environment jsdom
//
// A toast stack's place is chosen once, when it goes from empty to filled.
// Fail loud:
//   - a click in another column (or another Desktop window) arrives there,
//     and the stack stays where it is;
//   - its host hidden, gone or covered: it moves to a visible place; an
//     emptied stack keeps nothing and picks its place afresh;
//   - the stack's empty room passes clicks through; only the toasts take
//     them, and the column only while it scrolls;
//   - the Browser claim follows the column when it moves without resizing,
//     and goes when the stack empties;
//   - Desktop mode: one place, the work area's bottom right, above every
//     window and the resting dock, in CSS px at any zoom; an unmeasured
//     area never shrinks the column to nothing;
//   - the Org Chart and inert parts never host a stack.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const zoom = vi.hoisted(() => ({ scale: 1 }))
vi.mock('@/lib/app-zoom', async (orig) => ({ ...(await orig<object>()), boxScale: () => zoom.scale }))

import { useSettingsStore } from '@/stores/settings'
import { usePageViewStore } from '@/stores/page-view'
import { useToastStore } from '@/stores/toast'
import { overlayClaims } from '@/lib/browser-overlay'
import Toast, { dockOverlap, toastHasPlace, workRoom } from './Toast'

const HERE = dirname(fileURLToPath(import.meta.url))

function stack(): HTMLElement {
  const el = document.querySelector('[data-toast-stack]')
  if (!(el instanceof HTMLElement)) throw new Error('toast stack missing')
  return el
}
const host = (): HTMLElement | null => stack().parentElement
const column = (): HTMLElement => stack().querySelector('[data-toast-column]') as HTMLElement

function show(message: string, action?: { label: string; onClick: () => void }): void {
  act(() => {
    useToastStore.getState().addToast(message, 'info', undefined, action)
  })
}

/** A real press: down (focus moves into the pressed column, as a browser
 *  does on mousedown), the 200 ms poll, up, then the click. */
function pressAndRelease(el: HTMLElement): void {
  act(() => {
    fireEvent.pointerDown(el)
    fireEvent.mouseDown(el)
    el.focus()
    el.dispatchEvent(new FocusEvent('focusin', { bubbles: true }))
    vi.advanceTimersByTime(400)
    fireEvent.pointerUp(el)
    fireEvent.mouseUp(el)
    fireEvent.click(el)
    vi.advanceTimersByTime(400)
  })
}

/** Boxes by attribute, in window px. */
function boxes(map: Array<[string, { left: number; top: number; right: number; bottom: number }]>): () => void {
  const spy = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    const hit = map.find(([attr]) => this.hasAttribute(attr))
    const b = hit ? hit[1] : { left: 0, top: 0, right: 0, bottom: 0 }
    return { ...b, width: b.right - b.left, height: b.bottom - b.top, x: b.left, y: b.top, toJSON: () => ({}) } as DOMRect
  })
  return () => spy.mockRestore()
}

function TwoColumns({ hideA = false, dropA = false }: { hideA?: boolean; dropA?: boolean }): React.JSX.Element {
  return (
    <>
      {dropA ? null : (
        <div data-pane-item-id="a" style={hideA ? { display: 'none' } : undefined}>
          <div data-terminal-container="" data-testid="grid-a" tabIndex={0} />
        </div>
      )}
      <div data-pane-item-id="b">
        <div data-terminal-container="" data-testid="grid-b" tabIndex={0}>
          <button type="button" data-testid="in-b">
            in B
          </button>
        </div>
      </div>
    </>
  )
}

function Desktop({ narrow = false, maxed = false }: { narrow?: boolean; maxed?: boolean }): React.JSX.Element {
  return (
    <div role="region" aria-label="Desktop" data-desktop-canvas="" data-toast-host="workspace" data-testid="canvas">
      <div data-desktop-narrow-frame="" data-desktop-narrow={narrow ? '' : undefined}>
        <div data-desktop-windows="">
          <div data-desktop-window="chat" style={{ zIndex: maxed ? 40 : 1 }}>
            <div data-pane-item-id="chat">
              <div data-toast-host="pane" data-testid="chat-pane" tabIndex={0} />
            </div>
          </div>
          <div data-desktop-window="term" style={{ zIndex: 2 }}>
            <div data-pane-item-id="term">
              <div data-terminal-container="" data-testid="term-grid" tabIndex={0}>
                <button type="button" data-testid="in-term">
                  in the terminal
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  )
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'setInterval', 'clearTimeout', 'clearInterval'] })
  zoom.scale = 1
  useToastStore.setState({ toasts: [] })
  useSettingsStore.setState({ settingsOpen: false })
  usePageViewStore.setState({ page: 'agents', wikiProjectPath: null })
})

afterEach(() => {
  cleanup()
  useToastStore.setState({ toasts: [] })
  usePageViewStore.setState({ page: 'agents', wikiProjectPath: null })
  vi.restoreAllMocks()
  vi.useRealTimers()
})

describe('guard: a toast stack stays where it appeared', () => {
  it('a click in the other column arrives there, and the toast stays in its own', () => {
    render(
      <>
        <TwoColumns />
        <Toast />
      </>,
    )
    act(() => screen.getByTestId('grid-a').focus())
    show('Saved')
    expect(host()).toBe(screen.getByTestId('grid-a'))
    const clicked = vi.fn()
    screen.getByTestId('in-b').addEventListener('click', clicked)
    pressAndRelease(screen.getByTestId('in-b'))
    expect(clicked).toHaveBeenCalledTimes(1)
    expect(host()).toBe(screen.getByTestId('grid-a'))
    act(() => vi.advanceTimersByTime(2000))
    expect(host()).toBe(screen.getByTestId('grid-a'))
  })

  it('its host hidden, or gone: it moves to a visible place', () => {
    const r = render(
      <>
        <TwoColumns />
        <Toast />
      </>,
    )
    act(() => screen.getByTestId('grid-a').focus())
    show('Saved')
    r.rerender(
      <>
        <TwoColumns hideA />
        <Toast />
      </>,
    )
    act(() => vi.advanceTimersByTime(250))
    expect(host()).toBe(screen.getByTestId('grid-b'))
    r.rerender(
      <>
        <TwoColumns dropA />
        <Toast />
      </>,
    )
    act(() => vi.advanceTimersByTime(250))
    expect(host()).toBe(screen.getByTestId('grid-b'))
  })

  it('an emptied stack keeps nothing: the next toast picks its place afresh, with one claim', () => {
    const r = render(
      <>
        <TwoColumns />
        <Toast />
      </>,
    )
    act(() => screen.getByTestId('grid-a').focus())
    show('First')
    expect(host()).toBe(screen.getByTestId('grid-a'))
    act(() => useToastStore.setState({ toasts: [] }))
    expect(overlayClaims().filter((c) => c.kind === 'toast')).toHaveLength(0)
    r.rerender(
      <>
        <TwoColumns dropA />
        <Toast />
      </>,
    )
    show('Second')
    expect(host()).toBe(screen.getByTestId('grid-b'))
    expect(overlayClaims().filter((c) => c.kind === 'toast')).toHaveLength(1)
  })

  it('Dismiss and a toast\'s own button still work', () => {
    render(
      <>
        <TwoColumns />
        <Toast />
      </>,
    )
    const undo = vi.fn()
    show('Removed', { label: 'Undo', onClick: undo })
    act(() => {
      fireEvent.click(screen.getByText('Undo'))
    })
    expect(undo).toHaveBeenCalledTimes(1)
    expect(useToastStore.getState().toasts).toHaveLength(0)
    show('Saved')
    act(() => {
      fireEvent.click(screen.getByRole('button', { name: 'Dismiss' }))
    })
    expect(useToastStore.getState().toasts).toHaveLength(0)
  })

  it('its empty room passes clicks through; the toasts take them', () => {
    render(
      <>
        <TwoColumns />
        <Toast />
      </>,
    )
    show('Saved')
    expect(stack().className).toContain('pointer-events-none')
    expect(stack().className).not.toContain('pointer-events-auto')
    expect(column().className).toContain('pointer-events-none')
    expect((stack().querySelector('[data-toast-item]') as HTMLElement).className).toContain('pointer-events-auto')
  })

  it('the Browser claim follows the column when it moves without resizing, and goes when the stack empties', () => {
    let left = 100
    const spy = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      const b = this.hasAttribute('data-toast-column') ? { left, top: 20, right: left + 300, bottom: 80 } : { left: 0, top: 0, right: 0, bottom: 0 }
      return { ...b, width: b.right - b.left, height: b.bottom - b.top, x: b.left, y: b.top, toJSON: () => ({}) } as DOMRect
    })
    render(
      <>
        <TwoColumns />
        <Toast />
      </>,
    )
    show('Saved')
    act(() => vi.advanceTimersByTime(250))
    const claimAt = (): number | null => {
      const c = overlayClaims().find((x) => x.kind === 'toast')
      return c && c.area !== 'fullscreen' ? c.area.x : null
    }
    expect(claimAt()).toBe(100)
    // The sidebar opens: the column moves 240px, same size.
    left = 340
    act(() => vi.advanceTimersByTime(250))
    expect(claimAt()).toBe(340)
    act(() => useToastStore.setState({ toasts: [] }))
    expect(overlayClaims().filter((c) => c.kind === 'toast')).toHaveLength(0)
    spy.mockRestore()
  })

  it('the Org Chart in front, or an inert part: no stack there', () => {
    render(
      <>
        <div inert data-testid="inert-room">
          <div data-terminal-container="" data-testid="grid-inert" />
        </div>
        <Toast />
      </>,
    )
    show('Saved')
    expect(document.querySelector('[data-toast-stack]')).toBeNull()
    expect(toastHasPlace()).toBe(false)
    cleanup()
    usePageViewStore.setState({ page: 'orgChart' })
    render(
      <>
        <TwoColumns />
        <Toast />
      </>,
    )
    expect(toastHasPlace()).toBe(false)
  })
})

describe('guard: Desktop mode has one place for toasts', () => {
  it('the work area\'s bottom right, never a window\'s pane, above every window, under the Overview', () => {
    render(
      <>
        <Desktop />
        <Toast />
      </>,
    )
    act(() => screen.getByTestId('chat-pane').focus())
    show('From the Chat window')
    expect(host()).toBe(screen.getByTestId('canvas'))
    expect(stack().hasAttribute('data-toast-desktop')).toBe(true)
    expect(stack().hasAttribute('data-toast-pane')).toBe(false)
    expect(stack().style.bottom).toBe('16px')
    expect(stack().style.right).toBe('16px')
    expect(stack().style.top).toBe('')
    const z = Number(stack().style.zIndex)
    for (const w of document.querySelectorAll<HTMLElement>('[data-desktop-window]')) expect(z).toBeGreaterThan(Number(w.style.zIndex))
    expect(z).toBeLessThan(1000)
    // The canvas is its own layer, so that z never reaches the bar, the dock or their menus.
    expect(readFileSync(join(HERE, '../DesktopMode/DesktopCanvas.tsx'), 'utf8')).toMatch(/className="relative isolate flex/)
  })

  it('a click in another window arrives, and the stack stays in the corner', () => {
    render(
      <>
        <Desktop />
        <Toast />
      </>,
    )
    act(() => screen.getByTestId('chat-pane').focus())
    show('From the Chat window')
    const clicked = vi.fn()
    screen.getByTestId('in-term').addEventListener('click', clicked)
    pressAndRelease(screen.getByTestId('in-term'))
    expect(clicked).toHaveBeenCalledTimes(1)
    expect(host()).toBe(screen.getByTestId('canvas'))
  })

  it('a maximised window, and the narrow view: the same corner, above it', () => {
    const r = render(
      <>
        <Desktop maxed />
        <Toast />
      </>,
    )
    show('Saved')
    expect(Number(stack().style.zIndex)).toBeGreaterThan(40)
    r.rerender(
      <>
        <Desktop narrow />
        <Toast />
      </>,
    )
    act(() => vi.advanceTimersByTime(250))
    expect(host()).toBe(screen.getByTestId('canvas'))
    expect(stack().style.bottom).toBe('16px')
  })

  it('switching Desktop mode on and off moves the stack once each way', () => {
    const r = render(
      <>
        <TwoColumns />
        {null}
        <Toast />
      </>,
    )
    act(() => screen.getByTestId('grid-a').focus())
    show('Saved')
    expect(host()).toBe(screen.getByTestId('grid-a'))
    r.rerender(
      <>
        <TwoColumns />
        <Desktop />
        <Toast />
      </>,
    )
    act(() => vi.advanceTimersByTime(250))
    expect(host()).toBe(screen.getByTestId('canvas'))
    act(() => vi.advanceTimersByTime(1000))
    expect(host()).toBe(screen.getByTestId('canvas'))
    r.rerender(
      <>
        <TwoColumns />
        {null}
        <Toast />
      </>,
    )
    act(() => vi.advanceTimersByTime(250))
    expect(['grid-a', 'grid-b']).toContain(host()!.getAttribute('data-testid'))
  })

  it('the dock over the work area: the stack sits above where it rests; past the height the column scrolls', () => {
    const restore = boxes([
      ['data-desktop-canvas', { left: 0, top: 0, right: 1000, bottom: 700 }],
      ['data-desktop-dock', { left: 300, top: 640, right: 700, bottom: 700 }],
    ])
    render(
      <>
        <Desktop />
        <div data-desktop-dock="" data-dock-state="shown" />
        <Toast />
      </>,
    )
    show('Saved')
    act(() => vi.advanceTimersByTime(250))
    expect(stack().style.bottom).toBe('76px')
    expect(column().style.maxHeight).toBe('608px')
    expect(column().style.overflowY).toBe('auto')
    restore()
  })

  it('a dock hiding or hidden (or inert) lifts nothing; a dock mid-slide counts where it rests', () => {
    const restore = boxes([
      ['data-desktop-canvas', { left: 0, top: 0, right: 1000, bottom: 700 }],
      ['data-desktop-dock', { left: 300, top: 680, right: 700, bottom: 740 }],
      ['data-dock-parent', { left: 0, top: 0, right: 1000, bottom: 700 }],
    ])
    const canvas = document.createElement('div')
    canvas.setAttribute('data-desktop-canvas', '')
    const parent = document.createElement('div')
    parent.setAttribute('data-dock-parent', '')
    const dock = document.createElement('div')
    dock.setAttribute('data-desktop-dock', '')
    parent.appendChild(dock)
    document.body.append(canvas, parent)
    // Rests at 640 (its layout box); the slide has it at 680 for now.
    Object.defineProperty(dock, 'offsetParent', { get: () => parent })
    Object.defineProperty(dock, 'offsetTop', { get: () => 640 })
    dock.setAttribute('data-dock-state', 'shown')
    expect(dockOverlap(canvas, 1)).toBe(60)
    dock.setAttribute('data-dock-state', 'hidden')
    expect(dockOverlap(canvas, 1)).toBe(0)
    dock.setAttribute('data-dock-state', 'shown')
    dock.setAttribute('inert', '')
    expect(dockOverlap(canvas, 1)).toBe(0)
    canvas.remove()
    parent.remove()
    restore()
  })

  it('at 150 % zoom the lift and the room are CSS px (window px over boxScale)', () => {
    zoom.scale = 1.5
    const restore = boxes([
      ['data-desktop-canvas', { left: 0, top: 0, right: 1500, bottom: 1050 }],
      ['data-desktop-dock', { left: 450, top: 960, right: 1050, bottom: 1050 }],
    ])
    render(
      <>
        <Desktop />
        <div data-desktop-dock="" data-dock-state="shown" />
        <Toast />
      </>,
    )
    show('Saved')
    act(() => vi.advanceTimersByTime(250))
    expect(stack().style.bottom).toBe('76px')
    expect(column().style.maxHeight).toBe('608px')
    restore()
  })

  it('an area with no height yet leaves the column unclamped; a short one keeps room for a toast', () => {
    const el = document.createElement('div')
    el.setAttribute('data-desktop-canvas', '')
    let h = 0
    const spy = vi.spyOn(el, 'getBoundingClientRect').mockImplementation(() => ({ left: 0, top: 0, right: 100, bottom: h, width: 100, height: h, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect)
    expect(workRoom(el, 0, 1)).toBeNull()
    h = 40
    expect(workRoom(el, 0, 1)).toBe(48)
    h = 700
    expect(workRoom(el, 60, 1)).toBe(608)
    spy.mockRestore()
  })

  it('the column takes the wheel only while it scrolls', () => {
    const restore = boxes([['data-desktop-canvas', { left: 0, top: 0, right: 1000, bottom: 700 }]])
    const sh = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'scrollHeight')
    const ch = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientHeight')
    let tall = false
    Object.defineProperty(HTMLElement.prototype, 'scrollHeight', { configurable: true, get(this: HTMLElement) { return this.hasAttribute('data-toast-column') && tall ? 900 : 0 } })
    Object.defineProperty(HTMLElement.prototype, 'clientHeight', { configurable: true, get(this: HTMLElement) { return this.hasAttribute('data-toast-column') && tall ? 600 : 0 } })
    try {
      render(
        <>
          <Desktop />
          <Toast />
        </>,
      )
      show('Saved')
      act(() => vi.advanceTimersByTime(250))
      expect(column().className).toContain('pointer-events-none')
      tall = true
      show('Another')
      act(() => vi.advanceTimersByTime(250))
      expect(column().className).toContain('pointer-events-auto')
    } finally {
      const proto = HTMLElement.prototype as unknown as Record<string, unknown>
      if (sh) Object.defineProperty(HTMLElement.prototype, 'scrollHeight', sh)
      else delete proto.scrollHeight
      if (ch) Object.defineProperty(HTMLElement.prototype, 'clientHeight', ch)
      else delete proto.clientHeight
      restore()
    }
  })
})
