// @vitest-environment jsdom
// Ctrl+X and Ctrl+S from either message box tied to a
// terminal (the Thread's "Message the agent" box and the compose bar under
// the PTY) reach the terminal like Ctrl+C. Cmd chords keep their meaning.
// On Windows/Linux Ctrl+S stays the prompt stash except right after a
// passed Ctrl+X (Claude Code's send-now, Ctrl+X then Ctrl+S, within 1.5 s,
// no other key, no blur), and Ctrl+X with text selected is still Cut. Fail
// loud — no skip.
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, screen } from '@testing-library/react'
import type { JSX, ReactNode } from 'react'

const h = vi.hoisted(() => {
  const daemonCliGet = vi.fn(async (route: string) => {
    if (route === 'terminal/compose-history') return { items: [] }
    return []
  })
  const daemonCliPost = vi.fn(async (): Promise<unknown> => ({ ok: true }))
  return { daemonCliGet, daemonCliPost, isMac: true }
})

vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    daemonCliGet: primaryOnly(h.daemonCliGet),
    daemonCliPost: primaryOnly(h.daemonCliPost),
  }
})

vi.mock('@/kessel/daemon-ws', () => ({
  getDaemonWs: vi.fn(async () => {
    throw new Error('no daemon in test')
  }),
  getLocalDaemonWs: vi.fn(async () => {
    throw new Error('no daemon in test')
  }),
  invalidateDaemonWs: () => {},
  daemonWsBase: () => 'ws://127.0.0.1:1',
  daemonHttpBase: () => 'http://127.0.0.1:1',
}))

vi.mock('@/lib/desktop-chrome', async (orig) => ({
  ...(await orig<typeof import('@/lib/desktop-chrome')>()),
  isMacPlatform: () => h.isMac,
}))

import { TerminalComposeBar } from './TerminalComposeBar'
import { SessionViewChromeContext, type SessionViewChromeValue } from '@/components/SessionView/sessionViewChrome'

const CHROME: SessionViewChromeValue = {
  viewTab: 'thread',
  splitLeft: 'terminal',
  splitRight: 'thread',
  overlayAddr: 'sales',
  conversationId: null,
  agentName: 'proj-1',
  displayName: 'sales',
  projectPath: '/ws/sales',
}

function Chrome({ children }: { children: ReactNode }) {
  return <SessionViewChromeContext.Provider value={CHROME}>{children}</SessionViewChromeContext.Provider>
}

function box(): HTMLTextAreaElement {
  const ta = document.querySelector('[data-compose-bar] textarea')
  if (!ta) throw new Error('no message box')
  return ta as HTMLTextAreaElement
}

const DESTINATIONS = ['thread', 'pty'] as const

function bar(
  destination: (typeof DESTINATIONS)[number],
  inject: (data: string) => void,
  ids: { sessionId: string; draftId: string },
): JSX.Element {
  return (
    <Chrome>
      <TerminalComposeBar {...ids} workspacePath="/ws/sales" onInjectInput={inject} sendDestination={destination} />
    </Chrome>
  )
}

function renderBar(destination: (typeof DESTINATIONS)[number], inject: (data: string) => void): void {
  renderInPrimaryRoom(bar(destination, inject, { sessionId: 'sess-1', draftId: 'proj-1' }))
  expect(box().closest('[data-compose-destination]')?.getAttribute('data-compose-destination')).toBe(destination)
}

describe('Ctrl+X / Ctrl+S from the message box reach the terminal', () => {
  beforeEach(() => {
    cleanup()
    localStorage.clear()
    h.daemonCliPost.mockClear()
    h.isMac = true
  })
  afterEach(() => cleanup())

  for (const destination of DESTINATIONS) {
    describe(`${destination} box`, () => {
      it('Ctrl+X sends CAN and Ctrl+S sends DC3 (macOS), focus stays', () => {
        const inject = vi.fn()
        renderBar(destination, inject)
        const ta = box()
        ta.focus()
        fireEvent.keyDown(ta, { key: 'x', ctrlKey: true })
        fireEvent.keyDown(ta, { key: 's', ctrlKey: true })
        expect(inject.mock.calls).toEqual([['\x18'], ['\x13']])
        expect(document.activeElement).toBe(ta)
      })

      it('Ctrl+C still sends ETX beside them', () => {
        const inject = vi.fn()
        renderBar(destination, inject)
        fireEvent.keyDown(box(), { key: 'c', ctrlKey: true })
        expect(inject.mock.calls).toEqual([['\x03']])
      })

      it('Cmd+X, Cmd+S, Alt and IME send nothing', () => {
        const inject = vi.fn()
        renderBar(destination, inject)
        const ta = box()
        fireEvent.keyDown(ta, { key: 'x', metaKey: true })
        fireEvent.keyDown(ta, { key: 's', metaKey: true })
        fireEvent.keyDown(ta, { key: 'x', ctrlKey: true, altKey: true })
        fireEvent.keyDown(ta, { key: 's', ctrlKey: true, altKey: true })
        fireEvent.keyDown(ta, { key: 'x', ctrlKey: true, isComposing: true })
        fireEvent.keyDown(ta, { key: 's', ctrlKey: true, isComposing: true })
        expect(inject).not.toHaveBeenCalled()
      })

      it('on Windows/Linux Ctrl+S on its own stashes and sends nothing', () => {
        h.isMac = false
        const inject = vi.fn()
        renderBar(destination, inject)
        expect(stashShown()).toBe(false)
        fireEvent.keyDown(box(), { key: 's', ctrlKey: true })
        expect(inject).not.toHaveBeenCalled()
        expect(stashShown()).toBe(true)
      })

      it('on Windows/Linux Ctrl+X then Ctrl+S sends both bytes and does not stash', () => {
        h.isMac = false
        const inject = vi.fn()
        renderBar(destination, inject)
        const ta = box()
        fireEvent.keyDown(ta, { key: 'x', ctrlKey: true })
        // The Ctrl held (or pressed again) before the S is not another key.
        fireEvent.keyDown(ta, { key: 'Control', ctrlKey: true })
        fireEvent.keyDown(ta, { key: 's', ctrlKey: true })
        expect(inject.mock.calls).toEqual([['\x18'], ['\x13']])
        expect(stashShown()).toBe(false)
        // Used once: the next Ctrl+S stashes again.
        fireEvent.keyDown(ta, { key: 's', ctrlKey: true })
        expect(inject.mock.calls).toEqual([['\x18'], ['\x13']])
        expect(stashShown()).toBe(true)
      })

      it('on Windows/Linux Ctrl+X, another key, Ctrl+S stashes', () => {
        h.isMac = false
        const inject = vi.fn()
        renderBar(destination, inject)
        const ta = box()
        fireEvent.keyDown(ta, { key: 'x', ctrlKey: true })
        fireEvent.keyDown(ta, { key: 'a' })
        fireEvent.keyDown(ta, { key: 's', ctrlKey: true })
        expect(inject.mock.calls).toEqual([['\x18']])
        expect(stashShown()).toBe(true)
      })

      it('on Windows/Linux Ctrl+X, then Ctrl+S after more than 1.5 s, stashes', () => {
        h.isMac = false
        vi.useFakeTimers({ toFake: ['Date'] })
        try {
          const inject = vi.fn()
          renderBar(destination, inject)
          const ta = box()
          fireEvent.keyDown(ta, { key: 'x', ctrlKey: true })
          vi.setSystemTime(Date.now() + 1501)
          fireEvent.keyDown(ta, { key: 's', ctrlKey: true })
          expect(inject.mock.calls).toEqual([['\x18']])
          expect(stashShown()).toBe(true)
        } finally {
          vi.useRealTimers()
        }
      })

      it('on Windows/Linux Ctrl+X with text selected is left to the browser (Cut) and sends nothing', () => {
        h.isMac = false
        const inject = vi.fn()
        renderBar(destination, inject)
        const ta = box()
        fireEvent.change(ta, { target: { value: 'keep this' } })
        ta.focus()
        ta.setSelectionRange(0, 4)
        // fireEvent returns false when the box called preventDefault, which would stop the browser's Cut.
        expect(fireEvent.keyDown(ta, { key: 'x', ctrlKey: true })).toBe(true)
        expect(inject).not.toHaveBeenCalled()
        // A Cut doesn't arm send-now: the next Ctrl+S stashes the draft.
        expect(fireEvent.keyDown(ta, { key: 's', ctrlKey: true })).toBe(false)
        expect(inject).not.toHaveBeenCalled()
        // The caret alone (nothing selected) goes to the terminal.
        ta.setSelectionRange(2, 2)
        expect(fireEvent.keyDown(ta, { key: 'x', ctrlKey: true })).toBe(false)
        expect(inject.mock.calls).toEqual([['\x18']])
      })

      it('on macOS Cut is Cmd+X: Ctrl+X reaches the terminal with text selected too', () => {
        const inject = vi.fn()
        renderBar(destination, inject)
        const ta = box()
        fireEvent.change(ta, { target: { value: 'keep this' } })
        ta.setSelectionRange(0, 4)
        expect(fireEvent.keyDown(ta, { key: 'x', metaKey: true })).toBe(true)
        expect(inject).not.toHaveBeenCalled()
        expect(fireEvent.keyDown(ta, { key: 'x', ctrlKey: true })).toBe(false)
        expect(inject.mock.calls).toEqual([['\x18']])
      })

      it('Ctrl+Shift+X and Ctrl+Shift+S are left alone', () => {
        for (const mac of [true, false]) {
          cleanup()
          h.isMac = mac
          const inject = vi.fn()
          renderBar(destination, inject)
          expect(fireEvent.keyDown(box(), { key: 'X', ctrlKey: true, shiftKey: true })).toBe(true)
          expect(fireEvent.keyDown(box(), { key: 'S', ctrlKey: true, shiftKey: true })).toBe(true)
          expect(inject).not.toHaveBeenCalled()
          expect(stashShown()).toBe(false)
        }
      })

      it('on Windows/Linux a Ctrl+S held past key repeat, right after Ctrl+X, never stashes or opens the stash', () => {
        h.isMac = false
        const inject = vi.fn()
        renderBar(destination, inject)
        const ta = box()
        fireEvent.change(ta, { target: { value: 'keep this draft' } })
        ta.setSelectionRange(2, 2)
        fireEvent.keyDown(ta, { key: 'x', ctrlKey: true })
        fireEvent.keyDown(ta, { key: 's', ctrlKey: true })
        for (let i = 0; i < 3; i++) {
          // Still no browser Save dialog.
          expect(fireEvent.keyDown(ta, { key: 's', ctrlKey: true, repeat: true })).toBe(false)
        }
        expect(inject.mock.calls).toEqual([['\x18'], ['\x13']])
        expect(h.daemonCliPost).not.toHaveBeenCalled()
        expect(ta.value).toBe('keep this draft')
        // The same on an empty box, which would have opened the stash.
        fireEvent.change(ta, { target: { value: '' } })
        fireEvent.keyDown(ta, { key: 'x', ctrlKey: true })
        fireEvent.keyDown(ta, { key: 's', ctrlKey: true })
        fireEvent.keyDown(ta, { key: 's', ctrlKey: true, repeat: true })
        expect(stashShown()).toBe(false)
        // Let go and pressed again, it is the stash chord.
        fireEvent.change(ta, { target: { value: '' } })
        fireEvent.keyDown(ta, { key: 's', ctrlKey: true })
        expect(stashShown()).toBe(true)
      })

      for (const [what, act] of [
        ['a paste with the mouse', (ta: HTMLTextAreaElement) => fireEvent.paste(ta, { clipboardData: { items: [], files: [], types: [], getData: () => '' } })],
        ['a drop', (ta: HTMLTextAreaElement) => fireEvent.drop(ta, { dataTransfer: { items: [], files: [], types: [], getData: () => '' } })],
        ['a change of the words', (ta: HTMLTextAreaElement) => fireEvent.change(ta, { target: { value: '' + ta.value + ' ' } })],
      ] as const) {
        it(`on Windows/Linux ${what} between Ctrl+X and Ctrl+S forgets the Ctrl+X`, () => {
          h.isMac = false
          const inject = vi.fn()
          renderBar(destination, inject)
          const ta = box()
          fireEvent.keyDown(ta, { key: 'x', ctrlKey: true })
          act(ta)
          fireEvent.keyDown(ta, { key: 's', ctrlKey: true })
          expect(inject.mock.calls).toEqual([['\x18']])
        })
      }

      for (const next of [{ sessionId: 'sess-2', draftId: 'proj-1' }, { sessionId: 'sess-1', draftId: 'proj-2' }]) {
        it(`on Windows/Linux another ${next.sessionId === 'sess-2' ? 'session' : 'draft'} in the same box forgets the Ctrl+X`, () => {
          h.isMac = false
          const inject = vi.fn()
          const view = renderInPrimaryRoom(bar(destination, inject, { sessionId: 'sess-1', draftId: 'proj-1' }))
          const ta = box()
          fireEvent.keyDown(ta, { key: 'x', ctrlKey: true })
          view.rerender(bar(destination, inject, next))
          expect(box()).toBe(ta)
          fireEvent.keyDown(ta, { key: 's', ctrlKey: true })
          expect(inject.mock.calls).toEqual([['\x18']])
        })
      }

      it('on Windows/Linux a blur between Ctrl+X and Ctrl+S stashes', () => {
        h.isMac = false
        const inject = vi.fn()
        renderBar(destination, inject)
        const ta = box()
        ta.focus()
        fireEvent.keyDown(ta, { key: 'x', ctrlKey: true })
        fireEvent.blur(ta)
        fireEvent.focus(ta)
        fireEvent.keyDown(ta, { key: 's', ctrlKey: true })
        expect(inject.mock.calls).toEqual([['\x18']])
        expect(stashShown()).toBe(true)
      })
    })
  }
})

function stashShown(): boolean {
  return screen.queryByRole('button', { name: 'Close stash' }) !== null
}
