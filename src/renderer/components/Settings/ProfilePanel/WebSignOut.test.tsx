// @vitest-environment jsdom
// "Sign out" in the web version (WebSignOut.tsx): the last item of the
// profile panel's list. The server here knows sessions and the browser's one
// cookie, and takes `Authorization` before the cookie.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, renderHook, screen } from '@testing-library/react'

const env = vi.hoisted(() => ({ web: true }))
vi.mock('@/lib/is-web', () => ({ isWebClient: () => env.web }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))

import { WebSignOut } from './WebSignOut'
import { persistWebSessionToken, readWebSessionToken, WEB_SIGN_OUT_WAIT_MS } from '@/web/session-token'
import { signOutPage } from '@/web/sign-out'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { CONFIRM_DIALOG_CLOSED, useConfirmDialogStore } from '@/stores/confirm-dialog'
import ConfirmDialog from '@/components/ConfirmDialog/ConfirmDialog'
import { voice } from '@/stores/voice'
import { useHeldText } from '@/lib/unsaved-viewers'
import { hostScopedKey } from '@/lib/host-scoped-storage'
import { setHomeChatDraft, setProjectChatDraft } from '@/lib/composer-drafts'
import { noteLogin, resetLoginIdsForTests, sessionOf } from '@/lib/login-id'
import { resetSignInsForTests } from '@/lib/sign-in-here'
import { primaryScope } from '@/kessel/server-scope'
import { keepZenComposeDraft } from '@/lib/zen/zen-compose-drafts'

const HOST: ConnectHost = { id: 'web-same-origin', label: 'Studio', hostname: 'studio.example', port: 443, secure: true, username: 'a', token: 'key-a', remember: false, lastConnectedAt: null }
type Reply = number | 'network' | 'hang'
const server = { live: new Set<string>(), cookie: '', replies: [] as Reply[], asked: [] as Array<string | null>, hung: [] as Array<(r: Response) => void> }
const reload = vi.fn()
const confirm = vi.fn(async () => true)
const realConfirm = useConfirmDialogStore.getState().confirm
const realReload = signOutPage.reload

beforeEach(() => {
  env.web = true
  sessionStorage.clear()
  localStorage.clear()
  Object.assign(server, { live: new Set(['key-a', 'key-b']), cookie: 'key-b', replies: [], asked: [], hung: [] })
  persistWebSessionToken('key-a')
  useConnectHostStore.setState({ activeHost: HOST, hosts: [HOST] })
  resetLoginIdsForTests()
  resetSignInsForTests()
  noteLogin(sessionOf(primaryScope()), HOST, { id: 'u-a', username: 'a' })
  reload.mockReset()
  signOutPage.reload = reload
  confirm.mockReset()
  confirm.mockImplementation(async () => true)
  useConfirmDialogStore.setState({ confirm } as never)
  vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
    if (!url.endsWith('/cli/auth/logout')) return new Response('{}', { status: 404 })
    const bearer = new Headers(init.headers).get('Authorization')?.replace('Bearer ', '') ?? null
    server.asked.push(bearer)
    const reply = server.replies.shift() ?? 200
    if (reply === 'network') throw new TypeError('Failed to fetch')
    if (reply === 'hang') return new Promise<Response>((r) => server.hung.push(r))
    const who = bearer ?? server.cookie
    if (reply === 200) {
      if (!server.live.has(who)) return new Response('{}', { status: 401 })
      server.live.delete(who)
    }
    return new Response('{}', { status: reply })
  })
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  vi.useRealTimers()
  signOutPage.reload = realReload
  useConfirmDialogStore.setState({ confirm: realConfirm } as never)
  useConnectHostStore.setState({ activeHost: 'local', hosts: [], pendingSignIn: null })
  voice.store.setState({ call: null })
  setProjectChatDraft('g1', '')
})

const item = (): HTMLElement => screen.getByRole('button', { name: /Sign out|Signing out/ })
async function press(el: HTMLElement = item()): Promise<void> {
  await act(async () => {
    fireEvent.click(el)
    for (let i = 0; i < 5; i++) await Promise.resolve()
  })
}
/** Where the message box of `rest` is kept, for the login `id`. */
const draft = (host: string, rest: string, id = 'u-a'): string => hostScopedKey(host, `k2:composer:draft:as:${encodeURIComponent(`id:${id}`)}:${rest}`)

describe('Sign out in the web version', () => {
  it('guard: the desktop app never shows the item', () => {
    env.web = false
    render(<WebSignOut serverName="Studio" narrow={false} />)
    expect(screen.queryByRole('button', { name: 'Sign out' })).toBeNull()
  })

  it('guard: ended: the tab forgets its session, this server’s message-box drafts go (only those), and the page loads anew', async () => {
    localStorage.setItem(draft('studio.example', 'agent:p1:thread'), '')
    localStorage.setItem(draft('other.example', 'agent:p9'), 'kept elsewhere')
    localStorage.setItem('k2.promptStash.v1', 'saved drafts stay')
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    expect(server.asked).toEqual(['key-a'])
    expect(readWebSessionToken()).toBe('')
    expect(localStorage.getItem(draft('studio.example', 'agent:p1:thread'))).toBeNull()
    expect(localStorage.getItem(draft('other.example', 'agent:p9'))).toBe('kept elsewhere')
    expect(localStorage.getItem('k2.promptStash.v1')).toBe('saved drafts stay')
    expect(reload).toHaveBeenCalledTimes(1)
  })

  it('guard: refused: still signed in, the server named, Try again; nothing forgotten, no reload', async () => {
    server.replies = [403]
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    expect(screen.getByText('You’re still signed in.')).toBeTruthy()
    expect(screen.getByText('Studio didn’t end your session.')).toBeTruthy()
    expect(screen.getByText('If this keeps happening, change your password from your own device. That signs you out of Studio everywhere, your phone too.')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Try again' })).toBeTruthy()
    expect(readWebSessionToken()).toBe('key-a')
    expect(reload).not.toHaveBeenCalled()
  })

  it('guard: no answer in 10 seconds: that the server hasn’t answered and this computer may still be signed in, never that it is; a late yes still ends in the new page', async () => {
    vi.useFakeTimers()
    server.replies = ['hang']
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    expect(screen.getByText('Signing out…')).toBeTruthy()
    // The words stay where "Sign out" was: first in the row, the spinner after.
    expect(item().firstElementChild?.textContent).toBe('Signing out…')
    expect(item().lastElementChild?.hasAttribute('data-k2-spinner')).toBe(true)
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WEB_SIGN_OUT_WAIT_MS)
    })
    expect(screen.getByText('Studio hasn’t answered yet.')).toBeTruthy()
    expect(screen.queryByText('You’re still signed in.')).toBeNull()
    expect(screen.getByText('You may still be signed in here.')).toBeTruthy()
    expect(reload).not.toHaveBeenCalled()
    await act(async () => {
      server.hung[0](new Response('{}', { status: 200 }))
      await vi.advanceTimersByTimeAsync(0)
    })
    expect(readWebSessionToken()).toBe('')
    expect(reload).toHaveBeenCalledTimes(1)
  })

  it('guard: Try again asks about the same session; a 401 then (the first did arrive) is ended', async () => {
    server.replies = ['network', 401]
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    expect(screen.getByText('Studio hasn’t answered yet.')).toBeTruthy()
    await press(screen.getByRole('button', { name: 'Try again' }))
    expect(server.asked).toEqual(['key-a', 'key-a'])
    expect(reload).toHaveBeenCalledTimes(1)
  })

  it('guard: Try again stays with the session first asked about, even if the tab now holds another', async () => {
    server.replies = ['network', 200]
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    persistWebSessionToken('key-other')
    await press(screen.getByRole('button', { name: 'Try again' }))
    expect(server.asked).toEqual(['key-a', 'key-a'])
    // And the other sign-in stays.
    expect(readWebSessionToken()).toBe('key-other')
    expect(reload).not.toHaveBeenCalled()
  })

  it('guard: a sign-in that came meanwhile in this tab is never taken away', async () => {
    vi.useFakeTimers()
    server.replies = ['hang']
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    persistWebSessionToken('key-new')
    await act(async () => {
      server.hung[0](new Response('{}', { status: 200 }))
      await vi.advanceTimersByTimeAsync(0)
    })
    expect(readWebSessionToken()).toBe('key-new')
    expect(reload).not.toHaveBeenCalled()
  })

  it('guard: text not sent (this server’s terminal box, a chat’s draft): it asks first; Stay asks the server nothing', async () => {
    confirm.mockImplementation(async () => false)
    localStorage.setItem(draft('studio.example', 'agent:p1'), 'half a thought')
    setProjectChatDraft('g1', 'and another')
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    expect(confirm).toHaveBeenCalledWith(expect.objectContaining({ title: '2 messages aren’t sent', message: 'Signing out loses what isn’t sent.', confirmLabel: 'Sign out', cancelLabel: 'Stay' }))
    expect(server.asked).toEqual([])
  })

  it('guard: text in Home chat and in the agent’s Thread counts too', async () => {
    setHomeChatDraft('c1', 'typed in Home chat')
    keepZenComposeDraft('agent-1::studio.example', 'typed in the Thread')
    try {
      render(<WebSignOut serverName="Studio" narrow={false} />)
      await press()
      expect(confirm).toHaveBeenCalledWith(expect.objectContaining({ title: '2 messages aren’t sent' }))
    } finally {
      setHomeChatDraft('c1', '')
      keepZenComposeDraft('agent-1::studio.example', '')
    }
  })

  it('guard: another server’s terminal draft stays where it is, so it isn’t asked about', async () => {
    localStorage.setItem(draft('other.example', 'agent:p9'), 'kept elsewhere')
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    expect(confirm).not.toHaveBeenCalled()
    expect(reload).toHaveBeenCalledTimes(1)
  })

  describe('files with unsaved text', () => {
    /** Viewers on screen, each with a file; `unsaved: false` holds what the file has. */
    const open = (...files: Array<[string, boolean]>): void => files.forEach(([file, unsaved], i) => void renderHook(() => useHeldText(`v${i}`, `t${i}`, { edited: true, unsaved, file }, () => undefined)))
    const asked = (): unknown => (confirm.mock.calls as unknown[][])[0]?.[0]

    it('one: it asks by its name; Stay asks the server nothing and keeps the page', async () => {
      confirm.mockImplementation(async () => false)
      open(['/ws/notes.txt', true])
      render(<WebSignOut serverName="Studio" narrow={false} />)
      await press()
      expect(asked()).toMatchObject({ title: '“notes.txt” has text that isn’t saved', message: 'If you sign out now, it may be lost. Save it first.', confirmLabel: 'Sign out', cancelLabel: 'Stay', safeDefault: true })
      expect(server.asked).toEqual([])
      expect(reload).not.toHaveBeenCalled()
      expect(readWebSessionToken()).toBe('key-a')
    })

    it('Sign out goes on: the session ends and the page loads anew', async () => {
      open(['/ws/notes.txt', true])
      render(<WebSignOut serverName="Studio" narrow={false} />)
      await press()
      expect(server.asked).toEqual(['key-a'])
      expect(reload).toHaveBeenCalledTimes(1)
    })

    it('five, one of them in two viewers: the number, three names, and how many more', async () => {
      open(['/ws/a.md', true], ['/ws/b.md', true], ['/ws/b.md', true], ['/ws/c.md', true], ['/ws/d.md', true], ['/ws/e.md', true])
      render(<WebSignOut serverName="Studio" narrow={false} />)
      await press()
      expect(asked()).toMatchObject({ title: '5 files have text that isn’t saved', message: 'If you sign out now, it may be lost. Save it first.\na.md\nb.md\nc.md\nand 2 more' })
    })

    it('with a call and a message not sent: one window, a line for each', async () => {
      voice.store.setState({ call: { hostKey: 'studio.example', serverLabel: 'Studio', roomId: 'r1', roomName: 'Room', callId: 'c1', phase: 'connected' } as never })
      setProjectChatDraft('g1', 'half a thought')
      open(['/ws/notes.txt', true])
      render(<WebSignOut serverName="Studio" narrow={false} />)
      await press()
      expect(confirm).toHaveBeenCalledTimes(1)
      expect(asked()).toMatchObject({ title: 'Sign out?', message: 'Signing out ends the call.\nA message isn’t sent. If you sign out now, it’s lost.\n“notes.txt” has text that isn’t saved. If you sign out now, it may be lost. Save it first.' })
    })

    it('Stay has the focus', async () => {
      useConfirmDialogStore.setState({ confirm: realConfirm } as never)
      open(['/ws/notes.txt', true])
      const view = render(<><WebSignOut serverName="Studio" narrow={false} /><ConfirmDialog /></>)
      await press(screen.getByRole('button', { name: 'Sign out' }))
      expect(document.activeElement?.textContent).toBe('Stay')
      view.unmount()
      useConfirmDialogStore.setState({ ...CONFIRM_DIALOG_CLOSED })
    })

    it('guard: nothing unsaved, or its viewer has closed: no question', async () => {
      const closed = renderHook(() => useHeldText('gone', 'gone', { edited: true, unsaved: true, file: '/ws/gone.txt' }, () => undefined))
      closed.unmount()
      open(['/ws/notes.txt', false])
      render(<WebSignOut serverName="Studio" narrow={false} />)
      await press()
      expect(confirm).not.toHaveBeenCalled()
      expect(reload).toHaveBeenCalledTimes(1)
    })
  })

  it('guard: a running call: it asks first', async () => {
    voice.store.setState({ call: { hostKey: 'studio.example', serverLabel: 'Studio', roomId: 'r1', roomName: 'Room', callId: 'c1', phase: 'connected' } as never })
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    expect(confirm).toHaveBeenCalledWith(expect.objectContaining({ title: 'You’re in a call', message: 'Signing out ends the call.' }))
    expect(server.asked).toEqual(['key-a'])
  })

  it('guard: the tab keeps no copy but the page holds the session (the store’s): ended still forgets and loads anew', async () => {
    sessionStorage.clear()
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    expect(server.asked).toEqual(['key-a'])
    expect(reload).toHaveBeenCalledTimes(1)
  })

  it('guard: the tab’s storage throws: the store’s copy is asked about, and ended loads anew', async () => {
    const proto = Object.getPrototypeOf(sessionStorage) as Storage
    const spies = (['getItem', 'setItem', 'removeItem'] as const).map((m) =>
      vi.spyOn(proto, m).mockImplementation(() => {
        throw new DOMException('blocked', 'SecurityError')
      }),
    )
    try {
      render(<WebSignOut serverName="Studio" narrow={false} />)
      await press()
      expect(server.asked).toEqual(['key-a'])
      expect(reload).toHaveBeenCalledTimes(1)
    } finally {
      for (const spy of spies) spy.mockRestore()
    }
  })

  it('guard: both questions open with Stay focused, so Enter keeps things as they are', async () => {
    useConfirmDialogStore.setState({ confirm: realConfirm } as never)
    voice.store.setState({ call: { hostKey: 'studio.example', serverLabel: 'Studio', roomId: 'r1', roomName: 'Room', callId: 'c1', phase: 'connected' } as never })
    const view = render(<><WebSignOut serverName="Studio" narrow={false} /><ConfirmDialog /></>)
    for (const title of ['You’re in a call', 'A message isn’t sent']) {
      if (title !== 'You’re in a call') {
        voice.store.setState({ call: null })
        setProjectChatDraft('g1', 'half a thought')
      }
      await press(screen.getByRole('button', { name: 'Sign out' }))
      expect(screen.getByText(title)).toBeTruthy()
      expect(document.activeElement?.textContent).toBe('Stay')
      await act(async () => {
        fireEvent.click(screen.getByRole('button', { name: 'Stay' }))
        await Promise.resolve()
      })
    }
    expect(server.asked).toEqual([])
    view.unmount()
    useConfirmDialogStore.setState({ ...CONFIRM_DIALOG_CLOSED })
  })

  it('shows (no verdict): two tabs, two sign-ins in one browser: after this tab’s session ended and the reload, the browser’s cookie is the other person’s, and it still opens the page as them', async () => {
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    expect(reload).toHaveBeenCalledTimes(1)
    // What the new page has: no session of its own, and the browser's one
    // cookie, which belongs to the other sign-in (key-b) and still lives.
    expect(readWebSessionToken()).toBe('')
    expect(server.live.has('key-a')).toBe(false)
    expect(server.cookie).toBe('key-b')
    expect(server.live.has(server.cookie)).toBe(true)
  })
})

const ADVICE = 'If this keeps happening, change your password from your own device. That signs you out of Studio everywhere, your phone too.'
const outcome = (): HTMLElement => screen.getByRole('alertdialog')

describe('the outcome, in a dialog like the question', () => {
  it('guard: refused: a dialog named "You’re still signed in.", the reason and the advice, one button "Try again"; nothing is added to the list', async () => {
    server.replies = [403]
    const { container } = render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    const d = outcome()
    expect(d.getAttribute('aria-labelledby') && document.getElementById(d.getAttribute('aria-labelledby')!)?.textContent).toBe('You’re still signed in.')
    expect(d.textContent).toContain('Studio didn’t end your session.')
    expect(d.textContent).toContain(ADVICE)
    expect([...d.querySelectorAll('button')].map((b) => b.textContent).filter((t) => t === 'Try again')).toEqual(['Try again'])
    // The list never moves: the item stands alone.
    expect(container.querySelector('[data-web-sign-out]')!.children.length).toBe(1)
  })

  it('guard: no answer: a dialog named "Studio hasn’t answered yet.", that this computer may still be signed in, and the advice', async () => {
    server.replies = ['network']
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    const d = outcome()
    expect(document.getElementById(d.getAttribute('aria-labelledby')!)?.textContent).toBe('Studio hasn’t answered yet.')
    expect(d.textContent).toContain('You may still be signed in here.')
    expect(d.textContent).toContain(ADVICE)
    expect(d.textContent).not.toContain('You’re still signed in.')
  })

  it('guard: "Try again" has the keyboard when the dialog opens', async () => {
    server.replies = [403]
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0))
    })
    expect(document.activeElement?.textContent).toBe('Try again')
  })

  it('guard: the × closes it and the keyboard goes back to "Sign out"', async () => {
    server.replies = [403]
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /^Close/ }))
      await Promise.resolve()
    })
    expect(screen.queryByRole('alertdialog')).toBeNull()
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Sign out' }))
  })

  it('guard: a late refusal while "hasn’t answered yet" is open changes the same dialog', async () => {
    vi.useFakeTimers()
    server.replies = ['hang']
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WEB_SIGN_OUT_WAIT_MS)
    })
    expect(document.getElementById(outcome().getAttribute('aria-labelledby')!)?.textContent).toBe('Studio hasn’t answered yet.')
    await act(async () => {
      server.hung[0](new Response('{}', { status: 403 }))
      await vi.advanceTimersByTimeAsync(0)
    })
    expect(document.getElementById(outcome().getAttribute('aria-labelledby')!)?.textContent).toBe('You’re still signed in.')
    expect(screen.getAllByRole('alertdialog')).toHaveLength(1)
    expect(reload).not.toHaveBeenCalled()
  })

  it('guard: a late yes while "hasn’t answered yet" is open still signs out and loads the page anew', async () => {
    vi.useFakeTimers()
    server.replies = ['hang']
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WEB_SIGN_OUT_WAIT_MS)
    })
    expect(outcome()).toBeTruthy()
    await act(async () => {
      server.hung[0](new Response('{}', { status: 200 }))
      await vi.advanceTimersByTimeAsync(0)
    })
    expect(reload).toHaveBeenCalledTimes(1)
  })
})

describe('while it tries again, and a double click', () => {
  const title = (): string | null | undefined => document.getElementById(outcome().getAttribute('aria-labelledby')!)?.textContent
  const again = (): HTMLElement => outcome().querySelector<HTMLElement>('[data-web-sign-out-again]')!

  it('guard: during "Trying…" Esc and the × don’t close the dialog, and a late refusal of the first try leaves "Trying…" in place', async () => {
    vi.useFakeTimers()
    server.replies = ['hang', 'hang']
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WEB_SIGN_OUT_WAIT_MS)
    })
    expect(title()).toBe('Studio hasn’t answered yet.')
    await act(async () => {
      fireEvent.click(again())
      await vi.advanceTimersByTimeAsync(0)
    })
    expect(again().textContent).toBe('Trying…')
    await act(async () => {
      fireEvent.keyDown(document.body, { key: 'Escape' })
      fireEvent.click(screen.getByRole('button', { name: /Close/ }))
      await vi.advanceTimersByTimeAsync(0)
    })
    expect(screen.queryByRole('alertdialog')).not.toBeNull()
    expect(again().textContent).toBe('Trying…')
    // The first try's late refusal.
    await act(async () => {
      server.hung[0](new Response('{}', { status: 403 }))
      await vi.advanceTimersByTimeAsync(0)
    })
    expect(again().textContent).toBe('Trying…')
    expect(server.asked).toEqual(['key-a', 'key-a'])
  })

  it('guard: "Trying…" ends by its own time limit when the server never answers: the dialog can be closed and "Try again" is back', async () => {
    vi.useFakeTimers()
    server.replies = ['network', 'hang']
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    await act(async () => {
      fireEvent.click(again())
      await vi.advanceTimersByTimeAsync(0)
    })
    expect(again().textContent).toBe('Trying…')
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WEB_SIGN_OUT_WAIT_MS)
    })
    expect(again().textContent).toBe('Try again')
    expect(title()).toBe('Studio hasn’t answered yet.')
    await act(async () => {
      fireEvent.keyDown(document.body, { key: 'Escape' })
      await vi.advanceTimersByTimeAsync(0)
    })
    expect(screen.queryByRole('alertdialog')).toBeNull()
  })

  it('guard: if asking the server throws instead of answering, it counts as no answer, never stuck at "Trying…"', async () => {
    server.replies = ['network']
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    vi.stubGlobal('fetch', () => {
      throw new Error('no fetch')
    })
    await act(async () => {
      fireEvent.click(again())
      for (let i = 0; i < 8; i++) await Promise.resolve()
    })
    expect(again().textContent).toBe('Try again')
    expect(title()).toBe('Studio hasn’t answered yet.')
  })

  it('guard: a double click on "Sign out" while it gets ready starts one sign-out', async () => {
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await act(async () => {
      fireEvent.click(item())
      fireEvent.click(item())
      for (let i = 0; i < 8; i++) await Promise.resolve()
    })
    expect(server.asked).toEqual(['key-a'])
  })

  it('guard: after "Stay" the next click asks again (the guard is freed)', async () => {
    confirm.mockImplementation(async () => false)
    setProjectChatDraft('g1', 'half a thought')
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    await press()
    expect(confirm).toHaveBeenCalledTimes(2)
    expect(server.asked).toEqual([])
  })
})
