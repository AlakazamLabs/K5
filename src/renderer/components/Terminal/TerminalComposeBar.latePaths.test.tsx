// @vitest-environment jsdom
// A file for the message box uploads first; its path (or, on a server that takes
// files, its chip) goes into the box it was for whenever that is done. The cursor follows only if the person has done
// nothing since they dropped or pasted it: Enter in this box sends. Fail loud.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, createEvent, fireEvent } from '@testing-library/react'
import type { ServerScope } from '@/kessel/server-scope'

const h = vi.hoisted(() => ({ uploads: [] as Array<(ok: boolean) => void>, post: vi.fn(), chips: false }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_s: unknown, route: string) => (route === 'terminal/compose-history' ? { items: [] } : [])),
  daemonCliPost: h.post,
}))
vi.mock('@/kessel/daemon-ws', () => {
  const none = async (): Promise<never> => {
    throw new Error('no daemon in test')
  }
  return { getDaemonWs: none, getLocalDaemonWs: none, invalidateDaemonWs: () => {}, daemonWsBase: () => 'ws://127.0.0.1:1', daemonHttpBase: () => 'http://127.0.0.1:1' }
})
vi.mock('@/lib/handle-remote-drop', () => {
  const later = (names: (x: never) => string) => (_s: unknown, list: never[], _t: unknown, _c: unknown, build: (r: string[]) => string | null) =>
    new Promise<string | null>((done) => h.uploads.push((ok) => done(ok ? build(list.map((x) => `/up/${names(x)}`)) : null)))
  // A box that takes files keeps the paths the upload hands back.
  return { executeBrowserFileDrop: later((f: File) => f.name), executeRemoteDrop: later((p: string) => p.split('/').pop()!) }
})

import { TerminalComposeBar } from './TerminalComposeBar'
import { routeBrowserFileDrop, routeExternalDrop } from '@/lib/external-drop-router'
import { fakeScope } from '@/test-utils/fake-scope'
import { renderInRoom, testRoom } from '@/test-utils/room'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const scope = { ...fakeScope('remote:studio', { remote: true }), serverSupports: (f: string) => h.chips && f === 'thread-attachments-v1' } as ServerScope
const bar = (agent: string): React.JSX.Element => <TerminalComposeBar sessionId={`s-${agent}`} draftId={agent} workspacePath="/up" sendDestination={h.chips ? 'thread' : 'pty'} />
let view: ReturnType<typeof renderInRoom>
const room = testRoom({ tabs: {}, scope, isPrimary: true, projects: [], activeProjectId: null })
const box = (): HTMLTextAreaElement => document.querySelector<HTMLTextAreaElement>('[data-compose-bar] textarea')!
const file = (name: string): File => new File(['x'], name, { type: 'image/png' })
const paste = (name: string): void => {
  act(() => {
    fireEvent.keyDown(box(), { key: 'v', metaKey: true })
    fireEvent(box(), createEvent.paste(box(), { clipboardData: { files: [file(name)], items: [], types: ['Files'], getData: () => '' } }))
  })
}
const drop = (name: string): void => {
  const files: File[] = Object.assign([file(name)], { item: (i: number) => files[i] ?? null })
  act(() => void fireEvent.drop(box(), { dataTransfer: { files, items: [], types: ['Files'], getData: () => '' } }))
}
/** Dropped on the window from the desktop, handed to the box by the router. */
const dropOnWindow = (name: string): void => {
  ;(document as unknown as { elementFromPoint: () => Element }).elementFromPoint = () => box()
  act(() => void routeExternalDrop(scope, [`/desk/${name}`], { x: 1, y: 1 }))
}
const frames = (): Promise<void> => act(async () => void (await new Promise((r) => setTimeout(r, 60))))
/** Upload number `n` is done; then the box has had its frames. */
const uploaded = async (n = 0, ok = true): Promise<void> => {
  await act(async () => void (await vi.waitFor(() => expect(h.uploads.length).toBeGreaterThan(n))))
  await act(async () => h.uploads[n](ok))
  await frames()
}
const type = (text: string, caret: number): void => {
  act(() => {
    fireEvent.keyDown(box(), { key: text[caret - 1] })
    fireEvent.change(box(), { target: { value: text } })
    box().setSelectionRange(caret, caret)
  })
}
const put = (html: string): HTMLElement => {
  const el = document.body.appendChild(document.createElement('div'))
  el.setAttribute('data-put', '')
  el.innerHTML = html
  return el
}
const goTo = (el: HTMLElement): void => {
  act(() => {
    fireEvent.pointerDown(el)
    el.focus()
    fireEvent.keyDown(el, { key: 'q' })
  })
}

/** A box just drawn takes the cursor by itself: that is over before the test. */
const draw = async (what: React.JSX.Element): Promise<void> => {
  cleanup()
  view = renderInRoom(room, what)
  await frames()
  act(() => box().blur())
}

beforeEach(async () => {
  localStorage.clear()
  h.uploads.length = 0
  h.post.mockReset()
  h.chips = false
  await draw(bar('ada'))
})
afterEach(() => {
  cleanup()
  document.querySelectorAll('[data-put]').forEach((el) => el.remove())
})

describe('guard: a path that arrives late', () => {
  for (const [how, ask] of [['dropped on the box', drop], ['dropped on the window', dropOnWindow]] as const)
    it(`guard: ${how}, nothing done meanwhile: the box takes the cursor, after the path`, async () => {
      ask('a.png')
      await uploaded()
      expect([document.activeElement === box(), box().value, box().selectionStart]).toEqual([true, '/up/a.png ', 10])
    })

  it.each<[string, string, string]>([
    ['another field', '<input type="search">', 'input'],
    ['another terminal', '<div data-terminal-container=""><textarea></textarea></div>', 'textarea'],
  ])('guard: somebody types in %s by then: the path is in its box, the cursor stays, Enter sends nothing', async (_, html, sel) => {
    const other = put(html).querySelector<HTMLElement>(sel)!
    for (const ask of [drop, dropOnWindow]) {
      ask('a.png')
      goTo(other)
      await uploaded(h.uploads.length - 1)
      expect(document.activeElement).toBe(other)
    }
    fireEvent.keyDown(document.activeElement!, { key: 'Enter' })
    expect(box().value.split('/up/a.png').length).toBe(3)
    expect(h.post.mock.calls.filter(([, route]) => /write|post|send/.test(String(route)))).toEqual([])
  })

  it('guard: a dialog opened by itself meanwhile: it keeps the cursor, the path is in its box', async () => {
    drop('a.png')
    put('<div role="dialog" aria-modal="true"><button type="button">OK</button></div>')
    await uploaded()
    expect([document.activeElement === box(), box().value]).toEqual([false, '/up/a.png '])
  })

  it('guard: the box stands in a dialog itself: it takes the cursor there; with another dialog over it, it doesn’t', async () => {
    await draw(<div role="dialog" aria-modal="true">{bar('ada')}</div>)
    drop('a.png')
    await uploaded()
    expect([document.activeElement === box(), box().value]).toEqual([true, '/up/a.png '])
    act(() => box().blur())
    drop('b.png')
    put('<div role="dialog" aria-modal="true"><button type="button">OK</button></div>')
    await uploaded(1)
    expect([document.activeElement === box(), box().value.includes('/up/b.png ')]).toEqual([false, true])
  })

  it('guard: something else was pressed, the cursor on nothing: it stays there', async () => {
    drop('a.png')
    act(() => void fireEvent.pointerDown(put('<p>Words</p>')))
    await uploaded()
    expect([document.activeElement === document.body, box().value]).toEqual([true, '/up/a.png '])
  })

  it('guard: typing on in the same box: their caret stays where it was in their words, at once', async () => {
    act(() => box().focus())
    paste('a.png')
    type('look at  please', 8)
    // The next key comes before any frame: it lands behind the path.
    const held = vi.spyOn(window, 'requestAnimationFrame').mockImplementation(() => 0)
    await act(async () => h.uploads[0](true))
    const at = box().selectionStart
    held.mockRestore()
    expect([box().value, at]).toEqual(['look at /up/a.png  please', 18])
    type(`${box().value.slice(0, at)}now${box().value.slice(at)}`, at + 3)
    await frames()
    expect([document.activeElement === box(), box().value, box().selectionStart]).toEqual([true, 'look at /up/a.png now please', 21])
  })

  it('guard: a second file while the first uploads: each path arrives; the one dropped last brings the cursor', async () => {
    drop('a.png')
    drop('b.png')
    await uploaded(1)
    expect(document.activeElement).toBe(box())
    await uploaded(0)
    expect([document.activeElement === box(), box().value.includes('/up/a.png '), box().value.includes('/up/b.png ')]).toEqual([true, true, true])
  })

  it('guard: two at once, one fails: the other path is there', async () => {
    drop('a.png')
    drop('b.png')
    await uploaded(0, false)
    await uploaded(1)
    expect([document.activeElement === box(), box().value]).toEqual([true, '/up/b.png '])
  })

  it('guard: the place shows another agent by then: the path is in the words kept for the first', async () => {
    type('see ', 4)
    drop('a.png')
    view.rerender(bar('bob'))
    expect(box().value).toBe('')
    await frames()
    act(() => box().blur())
    await uploaded()
    expect([box().value, document.activeElement === box()]).toEqual(['', false])
    view.rerender(bar('ada'))
    expect(box().value).toBe('see /up/a.png ')
  })
})

describe('guard: a file that joins the box late', () => {
  const chips = (): string[] => [...document.querySelectorAll('[data-zen-attachment]')].map((el) => el.getAttribute('data-zen-attachment')!)
  beforeEach(async () => {
    h.chips = true
    await draw(bar('ada'))
  })

  it.each([['dropped on the box', drop], ['dropped on the window', dropOnWindow], ['pasted', paste]] as const)('guard: %s, nothing done meanwhile: the file is there and the box takes the cursor', async (_, ask) => {
    ask('a.png')
    await uploaded()
    expect([chips(), document.activeElement === box()]).toEqual([['a.png'], true])
  })

  it.each<[string, string, string]>([
    ['a terminal', '<div data-terminal-container=""><textarea></textarea></div>', 'textarea'],
    ['another field', '<input type="search">', 'input'],
  ])('guard: somebody types in %s by then: the file is in its box, the cursor stays, Enter sends nothing', async (_, html, sel) => {
    const other = put(html).querySelector<HTMLElement>(sel)!
    for (const [i, ask] of [drop, dropOnWindow, paste].entries()) {
      ask(`${i}.png`)
      goTo(other)
      await uploaded(i)
      expect(document.activeElement).toBe(other)
    }
    fireEvent.keyDown(document.activeElement!, { key: 'Enter' })
    expect(chips()).toEqual(['0.png', '1.png', '2.png'])
    expect(h.post.mock.calls.filter(([, route]) => /write|post|send/.test(String(route)))).toEqual([])
  })

  it('guard: the box got the cursor by itself meanwhile, nothing done: the caret goes behind the words, as after any file', async () => {
    type('look', 0)
    act(() => box().blur())
    drop('a.png')
    act(() => box().focus())
    await uploaded()
    expect([chips(), document.activeElement === box(), box().selectionStart]).toEqual([['a.png'], true, 4])
  })

  it('guard: typing on in the same box: their caret stays in their words', async () => {
    act(() => box().focus())
    paste('a.png')
    type('look  please', 5)
    await uploaded()
    expect([chips(), document.activeElement === box(), box().selectionStart]).toEqual([['a.png'], true, 5])
  })

  it('guard: the place shows another agent by then: the file is with the first', async () => {
    drop('a.png')
    view.rerender(bar('bob'))
    await frames()
    await uploaded()
    expect(chips()).toEqual([])
    view.rerender(bar('ada'))
    await frames()
    expect(chips()).toEqual(['a.png'])
  })
})

describe.each([['a path', false], ['a file of its own', true]] as const)('guard: %s, and the place shows another agent by the time it is there', (_, chips) => {
  const pointAt = (): void => void ((document as unknown as { elementFromPoint: () => Element }).elementFromPoint = () => box())
  /** The browser's own drop on the window: file objects, no paths. */
  const dropInBrowser = (name: string): void => {
    pointAt()
    act(() => void routeBrowserFileDrop(scope, [file(name)], { x: 1, y: 1 }))
  }
  const holds = (at = document.querySelector<HTMLElement>('[data-compose-bar]')!): string =>
    chips ? [...at.querySelectorAll('[data-zen-attachment]')].map((el) => el.getAttribute('data-zen-attachment')).join() : at.querySelector('textarea')!.value
  const there = chips ? 'a.png' : '/up/a.png '
  const asleep = (agent: string): React.JSX.Element => <TerminalComposeBar sessionId="" draftId={agent} workspacePath="/up" sendDestination={chips ? 'thread' : 'pty'} />
  beforeEach(() => void (h.chips = chips))

  for (const [how, ask] of [['on the box', drop], ['on the window', dropOnWindow], ['on the window, in the browser', dropInBrowser]] as const)
    for (const [who, place] of [['', bar], [', neither of them running', asleep]] as const)
      it(`guard: dropped ${how}${who}: it is with the first agent, not with the one shown`, async () => {
        await draw(place('ada'))
        ask('a.png')
        view.rerender(place('bob'))
        await frames()
        await uploaded()
        expect(holds()).toBe('')
        view.rerender(place('ada'))
        await frames()
        expect(holds()).toBe(there)
      })

  for (const [how, ask] of [['on the box', drop], ['on the window', dropOnWindow]] as const)
    it(`guard: dropped ${how}, and the first agent is shown in another place by then: it is there`, async () => {
      const two = (a: string, b: string | null): React.JSX.Element => <><div data-testid="one">{bar(a)}</div><div data-testid="two">{b && bar(b)}</div></>
      await draw(two('ada', null))
      ask('a.png')
      view.rerender(two('bob', 'ada'))
      await frames()
      await uploaded()
      const at = (id: string): HTMLElement => document.querySelector<HTMLElement>(`[data-testid="${id}"] [data-compose-bar]`)!
      expect([holds(at('one')), holds(at('two'))]).toEqual(['', there])
    })

  it('guard: the box is gone altogether by then: it is there when that agent is opened again', async () => {
    await draw(<div>{bar('ada')}</div>)
    dropOnWindow('a.png')
    view.rerender(<div />)
    await uploaded()
    view.rerender(<div>{bar('ada')}</div>)
    await frames()
    expect(holds()).toBe(there)
  })
})
