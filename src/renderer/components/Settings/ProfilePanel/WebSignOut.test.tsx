// @vitest-environment jsdom
// "Sign out" in the web version (WebSignOut.tsx): the last item of the
// profile panel's list. The server here knows sessions and the browser's one
// cookie, and takes `Authorization` before the cookie.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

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
import { hostScopedKey } from '@/lib/host-scoped-storage'
import { holdOpenBox, setProjectChatDraft } from '@/lib/composer-drafts'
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
const draft = (host: string, rest: string): string => hostScopedKey(host, `k2:composer:draft:${rest}`)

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

  it('guard: no answer in 10 seconds: only that the server hasn’t answered, claiming nothing; a late yes still ends in the new page', async () => {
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
    expect(screen.queryByText(/If this keeps happening/)).toBeNull()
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

  it('guard: text in an open chat box (Home chat keeps it only there) and in the agent’s Thread counts too', async () => {
    const release = holdOpenBox(() => 'typed in Home chat')
    keepZenComposeDraft('agent-1::studio.example', 'typed in the Thread')
    try {
      render(<WebSignOut serverName="Studio" narrow={false} />)
      await press()
      expect(confirm).toHaveBeenCalledWith(expect.objectContaining({ title: '2 messages aren’t sent' }))
    } finally {
      release()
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

  it('guard: the cookie alone (no copy in the tab or the store): ended loads anew', async () => {
    sessionStorage.clear()
    useConnectHostStore.setState({ activeHost: { ...HOST, token: '' } })
    server.cookie = 'key-a'
    render(<WebSignOut serverName="Studio" narrow={false} />)
    await press()
    expect(server.asked).toEqual([null])
    expect(server.live.has('key-a')).toBe(false)
    expect(reload).toHaveBeenCalledTimes(1)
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
