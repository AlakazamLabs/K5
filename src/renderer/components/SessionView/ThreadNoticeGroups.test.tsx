// @vitest-environment jsdom
// Notice groups in the desktop Thread (0.47.7):
//   - a run of 3+ job changes draws as one closed group row: the chip, the
//     words, its time span, Show; one window row, its members hidden;
//   - Show / Hide toggles it (aria-expanded, the label, the members);
//   - live: a new job change joins in place (same row, no new one); two
//     singles and a third become a group;
//   - a `#N` jump or a search hit on a member opens the group and lands on
//     the member (k2-fold-reveal);
//   - unread: the dot on the count (read cursor as the view opened, and
//     notices that came in while scrolled up);
//   - a notice that stands alone shows its time.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@/lib/scroll-within', () => ({ scrollWithin: (_list: Element, el: Element) => {
    scrolled.push(el)
    scrolledHidden.push(el.closest('[data-fold="folded"], [hidden]') !== null)
  },
}))
import { act, cleanup, fireEvent, screen } from '@testing-library/react'
import type { ReactNode } from 'react'
import { TabVisibilityContext } from '@/contexts/TabVisibilityContext'
import { ThreadOverlayPane } from './ThreadOverlayPane'
import { ThreadFloatSearch } from './ThreadFloatSearch'
import { ThreadComposeExtrasContext } from './threadComposeExtras'
import { THREAD_SEARCH_HIGHLIGHT_CURRENT } from './threadSearch'
import type { OverlayThreadItem, ThreadTurn } from './overlayThread'
import { renderInRoom, testRoom } from '@/test-utils/room'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { PRODUCT_NAME } from '@/lib/brand'
import { noticeSpan, noticeTime, noticeTimeFull } from '@/components/Thread/noticeTime'
import { resetThreadViewersForTests, setThreadViewerForTests } from '@/lib/thread-viewer'
import { __resetUnreadForTests, unreadKey, useUnreadStore } from '@/stores/unread'
import { SYSTEM_NOTICE_FEATURE } from '@/components/Thread/systemNotice'
import { noticeGroupKey } from '@/components/Thread/noticeGroups'
import { FOLD_REVEAL_EVENT } from '@/components/Thread/MessageFold'
import { BROKEN_THREAD, FAMILIES_THREAD, FOLDED_THREAD, OLD_SERVER_THREAD, T0, agentMessage, jobNotice, personMessage } from '@/components/Thread/noticeGroups.fixtures'

vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(async () => ({ ok: true, items: [], has_more: false })),
  daemonCliPost: vi.fn(async () => ({ ok: true })),
}))

const threadHook = vi.hoisted(() => ({
  items: [] as OverlayThreadItem[],
  conversationId: 'c',
  error: null as string | null,
  posting: false,
  post: async () => {},
  answer: async () => {},
  voidCard: async () => {},
  hasMore: false,
  loadingOlder: false,
  loaded: true,
  loadOlder: async () => {},
  loadAll: undefined as undefined | (() => Promise<void>),
  loadBack: async () => {},
  turn: null as ThreadTurn | null,
  turnsReported: true,
  outbox: [] as OverlayThreadItem[],
}))
const hookState = vi.hoisted(() => ({ force: null as null | ((n: (x: number) => number) => void) }))
vi.mock('./useOverlayThread', async () => {
  const { useState } = await import('react')
  return {
    useOverlayThread: () => {
      const [, force] = useState(0)
      hookState.force = force
      return threadHook
    },
  }
})
vi.mock('@/stores/settings', () => ({
  useSettingsStore: (sel: (s: { editor: { fontSize: number } }) => unknown) => sel({ editor: { fontSize: 13 } }),
}))

/** The Thread's items changed (the pane is memoized: re-render it). */
function setItems(items: OverlayThreadItem[]): void {
  threadHook.items = items
  act(() => hookState.force?.((n) => n + 1))
}

/** The window's server, reporting that it posts notices (or not). */
function scopeWith(notices: boolean): ServerScope {
  const base = primaryScope()
  return Object.create(base, {
    serverSupports: { value: (f: string) => (f === SYSTEM_NOTICE_FEATURE ? notices : base.serverSupports(f as never)) },
  }) as ServerScope
}
const room = testRoom({ tabs: {}, scope: scopeWith(true) })

function renderPane(children?: ReactNode): void {
  renderInRoom(
    room,
    <TabVisibilityContext.Provider value={true}>
      <div data-testid="host" data-thread-floats-host="">
        <div data-thread-floats="">
          <ThreadFloatSearch />
        </div>
        <ThreadOverlayPane addr="website-agent" conversationId="c" />
        {children}
      </div>
    </TabVisibilityContext.Provider>,
  )
}

/** The window's rows (a group is one). */
const windowRows = (): string[] =>
  Array.from(document.querySelectorAll('[data-testid="thread-overlay-column"] > [data-zen-message]')).map((el) => el.getAttribute('data-zen-message') ?? '')
const group = (): HTMLElement => screen.getByTestId('thread-notice-group')
const button = (): HTMLElement => screen.getByTestId('thread-notice-group-button')
const members = (): HTMLElement => screen.getByTestId('thread-notice-group-members')
const words = (): string => screen.getByTestId('thread-notice-group-words').textContent ?? ''
const now = (): number => Math.floor(Date.now() / 1000)

const scrolled = vi.hoisted((): Element[] => [])
/** Was the row hidden (in a closed group) when the jump measured it? */
const scrolledHidden = vi.hoisted((): boolean[] => [])

beforeEach(() => {
  scrolled.length = 0
  scrolledHidden.length = 0
  __resetUnreadForTests()
  setThreadViewerForTests(room.scope, { principal: 'owner', aliases: [] })
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe(): void {}
      unobserve(): void {}
      disconnect(): void {}
    },
  )
  Element.prototype.scrollIntoView = function (this: Element) {
    scrolled.push(this)
  } as Element['scrollIntoView']
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  resetThreadViewersForTests()
  __resetUnreadForTests()
  threadHook.items = []
})

describe('a run of job changes in the Thread', () => {
  it('draws one closed group row: the chip, the words, its time span and Show', () => {
    threadHook.items = FOLDED_THREAD
    renderPane()
    expect(windowRows()).toEqual(['m1', noticeGroupKey('j1'), 'a1'])
    expect(button().textContent).toContain(`${PRODUCT_NAME} · system`)
    expect(words()).toBe('4 jobs added by this workspace’s agent: collect-stats, backup-db, sync-prices and rotate-logs')
    expect(screen.getByTestId('thread-notice-group-count').textContent).toBe('4 jobs added')
    expect(screen.getByTestId('thread-notice-group-time').textContent).toBe(noticeSpan(T0 + 2 * 60, T0 + 5 * 60, now()))
    expect(screen.getByTestId('thread-notice-group-verb').textContent).toBe('Show')
    expect(button().tagName).toBe('BUTTON')
    expect(button().getAttribute('aria-expanded')).toBe('false')
    expect(button().getAttribute('aria-label')).toBe(`4 jobs added by this workspace’s agent, ${noticeSpan(T0 + 2 * 60, T0 + 5 * 60, now())}. Show them.`)
    expect(button().getAttribute('aria-controls')).toBe(members().id)
    expect(members().getAttribute('role')).toBe('group')
    expect(members().getAttribute('aria-label')).toBe('4 jobs added by this workspace’s agent')
    expect(members().hidden).toBe(true)
    expect(members().getAttribute('data-fold')).toBe('folded')
    // The members are there, drawn as today's rows, but hidden.
    expect(Array.from(members().querySelectorAll('[data-zen-message]')).map((el) => el.getAttribute('data-zen-message'))).toEqual(['j1', 'j2', 'j3', 'j4'])
    expect(members().querySelectorAll('[data-testid="thread-system-notice"]')).toHaveLength(4)
    expect(screen.queryByTestId('thread-notice-group-unread')).toBeNull()
  })

  it('reads the words on an older server (no subject or actor fields)', () => {
    threadHook.items = OLD_SERVER_THREAD
    renderPane()
    expect(words()).toBe('4 jobs added by this workspace’s agent: collect-stats, backup-db, sync-prices and rotate-logs')
  })

  it('folds nothing on a server that does not post notices (they are bubbles there)', () => {
    const plain = testRoom({ tabs: {}, scope: scopeWith(false) })
    setThreadViewerForTests(plain.scope, { principal: 'owner', aliases: [] })
    threadHook.items = FOLDED_THREAD
    renderInRoom(plain, <ThreadOverlayPane addr="website-agent" conversationId="c" />)
    expect(screen.queryByTestId('thread-notice-group')).toBeNull()
    expect(windowRows()).toEqual(FOLDED_THREAD.map((it) => it.id))
  })

  it('Show opens it (Hide, the members shown); Hide closes it', () => {
    threadHook.items = FOLDED_THREAD
    renderPane()
    fireEvent.click(button())
    expect(button().getAttribute('aria-expanded')).toBe('true')
    expect(button().getAttribute('aria-label')).toBe(`4 jobs added by this workspace’s agent, ${noticeSpan(T0 + 2 * 60, T0 + 5 * 60, now())}. Hide them.`)
    expect(screen.getByTestId('thread-notice-group-verb').textContent).toBe('Hide')
    expect(group().hasAttribute('data-open')).toBe(true)
    expect(members().hidden).toBe(false)
    expect(members().getAttribute('data-fold')).toBe('open')
    // Every line inside says when it happened, without hovering; hover adds
    // the date and the second.
    const lines = Array.from(members().querySelectorAll<HTMLElement>('[data-testid="thread-system-notice-time"]'))
    expect(lines.map((el) => el.textContent)).toEqual([2, 3, 4, 5].map((m) => noticeTime(T0 + m * 60, now())))
    expect(lines[0]!.title).toBe(noticeTimeFull(T0 + 2 * 60))
    fireEvent.click(button())
    expect(button().getAttribute('aria-expanded')).toBe('false')
    expect(members().hidden).toBe(true)
  })

  it('a run that breaks (a secrets pause, an agent message) draws every notice alone, each with its time', () => {
    threadHook.items = BROKEN_THREAD
    renderPane()
    expect(screen.queryByTestId('thread-notice-group')).toBeNull()
    expect(windowRows()).toEqual(BROKEN_THREAD.map((it) => it.id))
    const times = screen.getAllByTestId('thread-system-notice-time').map((el) => el.textContent)
    expect(times).toHaveLength(7)
    expect(times[0]).toBe(noticeTime(T0 + 60, now()))
    for (const t of times) expect(t, 'a clock time, never "… ago"').toMatch(/\d:\d\d/)
  })
})

describe('every family in the table', () => {
  it('draws one group row per family; a job-change pair and a job-run pair stay apart', () => {
    threadHook.items = FAMILIES_THREAD
    renderPane()
    expect(windowRows()).toEqual(['f0', noticeGroupKey('r1'), noticeGroupKey('m1'), noticeGroupKey('h1'), noticeGroupKey('s1'), 'c1', 'c2', 'c3', 'c4'])
    expect(screen.getAllByTestId('thread-notice-group-count').map((el) => el.textContent)).toEqual([
      '3 jobs ran',
      '3 reminder updates',
      '3 heartbeat changes',
      '3 sidecars landed',
    ])
  })
})

describe('live', () => {
  it('a new job change joins the group in place: the same row, the count and "and N more" move, the names stay', () => {
    threadHook.items = FOLDED_THREAD.slice(0, 5)
    renderPane()
    const row = group()
    expect(words()).toBe('4 jobs added by this workspace’s agent: collect-stats, backup-db, sync-prices and rotate-logs')
    setItems([...FOLDED_THREAD.slice(0, 5), jobNotice('j5', 7, 'warm-cache', 'added')])
    expect(group()).toBe(row)
    expect(windowRows()).toEqual(['m1', noticeGroupKey('j1')])
    expect(words()).toBe('5 jobs added by this workspace’s agent: collect-stats, backup-db, sync-prices and 2 more')
    expect(screen.getByTestId('thread-notice-group-time').textContent).toBe(noticeSpan(T0 + 2 * 60, T0 + 7 * 60, now()))
  })

  it('in an open group the new member shows open too', () => {
    threadHook.items = FOLDED_THREAD.slice(0, 5)
    renderPane()
    fireEvent.click(button())
    setItems([...FOLDED_THREAD.slice(0, 5), jobNotice('j5', 7, 'warm-cache', 'changed')])
    expect(button().getAttribute('aria-expanded')).toBe('true')
    expect(members().hidden).toBe(false)
    expect(members().querySelector('[data-zen-message="j5"]')).not.toBeNull()
    expect(words()).toBe('5 job changes by this workspace’s agent: collect-stats, backup-db, sync-prices and 2 more')
  })

  it('two singles and a third arriving become a group', () => {
    const three = FOLDED_THREAD.slice(0, 4)
    threadHook.items = three.slice(0, 3)
    renderPane()
    expect(windowRows()).toEqual(['m1', 'j1', 'j2'])
    setItems(three)
    expect(windowRows()).toEqual(['m1', noticeGroupKey('j1')])
    expect(words()).toBe('3 jobs added by this workspace’s agent: collect-stats, backup-db and sync-prices')
  })
})

describe('links in', () => {
  it('a #N jump to a member opens the group, scrolls to the member and highlights it', () => {
    // j2 is seq 3.
    threadHook.items = [...FOLDED_THREAD, personMessage('m2', 7, 'what about #3?')]
    renderPane()
    expect(button().getAttribute('aria-expanded')).toBe('false')
    const link = document.querySelector<HTMLElement>('[data-zen-message="m2"] [data-k2-thread-ref-link]')
    if (!link) throw new Error('no #3 link')
    fireEvent.click(link)
    expect(button().getAttribute('aria-expanded')).toBe('true')
    const j2 = members().querySelector<HTMLElement>('[data-zen-message="j2"]')
    expect(j2?.getAttribute('data-highlight')).toBe('true')
    expect(scrolled).toContain(j2)
  })

  it('a #N jump measures the member only once its group is open, and never flushes inside the commit', () => {
    const errors = vi.spyOn(console, 'error').mockImplementation(() => {})
    try {
      threadHook.items = [...FOLDED_THREAD, personMessage('m2', 7, 'what about #3?')]
      renderPane()
      const link = document.querySelector<HTMLElement>('[data-zen-message="m2"] [data-k2-thread-ref-link]')
      if (!link) throw new Error('no #3 link')
      fireEvent.click(link)
      const j2 = members().querySelector<HTMLElement>('[data-zen-message="j2"]')
      expect(scrolled).toEqual([j2])
      expect(scrolledHidden).toEqual([false])
      expect(errors.mock.calls.filter((c) => String(c[0]).includes('flushSync'))).toEqual([])
    } finally {
      errors.mockRestore()
    }
  })

  it('a #N jump to a member outside the drawn rows draws its group, opens it, then scrolls', () => {
    const later = Array.from({ length: 400 }, (_, i) => personMessage(`p${i}`, 10 + i, `note ${i}`))
    threadHook.items = [...FOLDED_THREAD, ...later, personMessage('last', 500, 'what about #3?')]
    renderPane()
    expect(windowRows()).not.toContain(noticeGroupKey('j1'))
    const link = document.querySelector<HTMLElement>('[data-zen-message="last"] [data-k2-thread-ref-link]')
    if (!link) throw new Error('no #3 link')
    fireEvent.click(link)
    expect(button().getAttribute('aria-expanded')).toBe('true')
    expect(scrolled).toEqual([members().querySelector('[data-zen-message="j2"]')])
    expect(scrolledHidden).toEqual([false])
  })

  it('k2-fold-reveal from inside a closed group opens it', () => {
    threadHook.items = FOLDED_THREAD
    renderPane()
    const j3 = members().querySelector<HTMLElement>('[data-zen-message="j3"]')
    if (!j3) throw new Error('no j3')
    act(() => {
      j3.dispatchEvent(new CustomEvent(FOLD_REVEAL_EVENT, { bubbles: true }))
    })
    expect(button().getAttribute('aria-expanded')).toBe('true')
  })

  describe('a search hit on a member', () => {
    const g = globalThis as unknown as { CSS?: unknown; Highlight?: unknown }
    let reg: Map<string, { ranges: Range[] }>
    let prev: { css: unknown; h: unknown }
    beforeEach(() => {
      prev = { css: g.CSS, h: g.Highlight }
      reg = new Map()
      g.CSS = { highlights: reg }
      g.Highlight = class {
        ranges: Range[]
        constructor(...r: Range[]) {
          this.ranges = r
        }
      }
    })
    afterEach(() => {
      g.CSS = prev.css
      g.Highlight = prev.h
    })

    it('opens the group and lands the highlight on the member', async () => {
      threadHook.items = FOLDED_THREAD
      renderPane()
      fireEvent.click(screen.getByTestId('thread-search-button'))
      fireEvent.change(screen.getByLabelText('Search messages in this Thread'), { target: { value: 'sync-prices' } })
      for (let i = 0; i < 2; i++) {
        await act(async () => {
          await new Promise((r) => requestAnimationFrame(() => r(null)))
        })
      }
      // Its name, its script, its grant and its disable line: all in j3.
      expect(screen.getByTestId('thread-search-count').textContent).toContain('1 of 4')
      expect(button().getAttribute('aria-expanded')).toBe('true')
      const current = reg.get(THREAD_SEARCH_HIGHLIGHT_CURRENT)?.ranges[0]
      expect(current?.toString()).toBe('sync-prices')
      expect(current?.startContainer.parentElement?.closest('[data-zen-message]')?.getAttribute('data-zen-message')).toBe('j3')
    })
  })
})

describe('unread', () => {
  function readCursor(lastReadSeq: number, unread: number): void {
    useUnreadStore.setState({
      byKey: {
        [unreadKey('thread', 'c')]: { kind: 'thread', id: 'c', projectId: null, lastReadSeq, lastSeq: 7, unread, waiting: 0, muted: false, mutedUntil: null },
      },
    })
  }

  it('a group with notices past the read cursor wears the dot on its count (no divider), and says ", new"', () => {
    readCursor(1, 5)
    threadHook.items = FOLDED_THREAD
    renderPane()
    const dot = screen.getByTestId('thread-notice-group-unread')
    expect(dot.nextElementSibling).toBe(screen.getByTestId('thread-notice-group-count'))
    expect(button().getAttribute('aria-label')).toBe(`4 jobs added by this workspace’s agent, new, ${noticeSpan(T0 + 2 * 60, T0 + 5 * 60, now())}. Show them.`)
    expect(button().getAttribute('aria-expanded')).toBe('false')
    expect(document.querySelector('[role="separator"]')).toBeNull()
  })

  it('no dot when the cursor is past the group', () => {
    readCursor(6, 1)
    threadHook.items = FOLDED_THREAD
    renderPane()
    expect(screen.queryByTestId('thread-notice-group-unread')).toBeNull()
  })

  it('notices that arrive while the reader is scrolled up get the dot', () => {
    threadHook.items = [personMessage('m1', 1), agentMessage('a1', 2)]
    renderPane()
    const list = screen.getByTestId('thread-overlay-list')
    const box = { scrollHeight: 800, clientHeight: 200, scrollTop: 600 }
    Object.defineProperty(list, 'scrollHeight', { configurable: true, get: () => box.scrollHeight })
    Object.defineProperty(list, 'clientHeight', { configurable: true, get: () => box.clientHeight })
    Object.defineProperty(list, 'scrollTop', { configurable: true, get: () => box.scrollTop, set: (v: number) => (box.scrollTop = v) })
    // The first scroll after the list gets a height is a resize; then up.
    fireEvent.scroll(list)
    box.scrollTop = 100
    fireEvent.scroll(list)
    setItems([personMessage('m1', 1), agentMessage('a1', 2), jobNotice('n1', 3, 'a', 'added'), jobNotice('n2', 4, 'b', 'added'), jobNotice('n3', 5, 'c', 'added')])
    expect(screen.getByTestId('thread-notice-group-unread')).not.toBeNull()
  })
})

describe('only in the agent’s own Thread', () => {
  it.each([
    ['a project chat', { readAs: { kind: 'project' as const, id: 'g1' } }],
    ['a ticket chat', { onPosted: () => {} }],
  ])('%s draws its notices alone, never folded', (_what, extras) => {
    threadHook.items = FOLDED_THREAD
    renderInRoom(
      room,
      <TabVisibilityContext.Provider value={true}>
        <ThreadComposeExtrasContext.Provider value={extras}>
          <ThreadOverlayPane addr="website-agent" conversationId="c" />
        </ThreadComposeExtrasContext.Provider>
      </TabVisibilityContext.Provider>,
    )
    expect(screen.queryByTestId('thread-notice-group')).toBeNull()
    expect(windowRows()).toEqual(['m1', 'j1', 'j2', 'j3', 'j4', 'a1'])
  })
})
