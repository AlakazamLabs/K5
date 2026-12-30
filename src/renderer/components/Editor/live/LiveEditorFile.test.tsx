// @vitest-environment jsdom

// A live file in the new editors (build-editors.md E4a): the kit's Live
// editor inside the markdown editor, over a scripted `WS /cli/docs/live`.
// Pinned here:
//   - alone: no Live chip, no avatar stack; the status line says "All changes saved";
//   - someone else here (an agent counts): the chip, the stack (you first, no
//     away people), the panel opens with "Here 2" and "Away 1";
//   - disconnected: the bar with the offline line, the Live tab's count struck,
//     the people "last seen…", Live edits off with its reason, the status line
//     "Not connected";
//   - an outside save merged in: the bar; Use their version calls the route
//     with the save's rev, then offers Undo;
//   - a refusal: a Changes row with Ask <holder>;
//   - read only: opens in Read, Write off with "Ask <owner> for edit access";
//   - live off (the core turned off mid-session): onCoreOff, the editor stays.

import '../../../../../vendor/k2-mpc-base/client/test/jsdom-shims'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'

const post = vi.hoisted(() => vi.fn(async (_s: unknown, route: string, _b?: unknown): Promise<unknown> => ({ ok: true, route })))
vi.mock('@/lib/daemon-cli', async (orig) => ({ ...(await orig<typeof import('@/lib/daemon-cli')>()), daemonCliPost: post }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))

import { LiveConnectError, parseClose, type LiveClientFrame, type LiveClose, type LiveServerFrame, type LiveTransport, type LiveWelcome } from '@/lib/docs-live-transport'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { sha256Hex } from '@/lib/editor/save-model/write'
import type { ServerScope } from '@/kessel/server-scope'
import type { TappedWelcome } from '@/lib/editor/live/transport-tap'
import { RoomProvider } from '@/components/Room/RoomContext'
import { LiveEditorFile } from './LiveEditorFile'
import { PRODUCT_NAME } from '@/lib/brand'

const openFileAsTab = vi.fn()

const SELF = 'person:owner'
const DOC = '# Harbor\n\nIntro.\n\n## Setup\n\nClone it.\n\n## Configuration\n\nA table.\n'

class ScriptedTransport implements LiveTransport {
  connects = 0
  sent: LiveClientFrame[] = []
  down = false
  private frameCbs = new Set<(f: LiveServerFrame) => void>()
  private closeCbs = new Set<(e: LiveClose) => void>()
  private isOpen = false
  constructor(private welcome: Partial<TappedWelcome> = {}) {}
  get open(): boolean {
    return this.isOpen
  }
  connect(): Promise<LiveWelcome> {
    this.connects += 1
    // While down, a reconnect never answers.
    if (this.down) return new Promise(() => undefined)
    this.isOpen = true
    return Promise.resolve({ root: 'source', version: 1, text: DOC, client: 100 + this.connects, self: SELF, rights: 'edit', features: ['view_address'], ...this.welcome } as LiveWelcome)
  }
  send(f: LiveClientFrame): void {
    if (this.isOpen) this.sent.push(f)
  }
  onFrame(cb: (f: LiveServerFrame) => void): () => void {
    this.frameCbs.add(cb)
    return () => void this.frameCbs.delete(cb)
  }
  onClose(cb: (e: LiveClose) => void): () => void {
    this.closeCbs.add(cb)
    return () => void this.closeCbs.delete(cb)
  }
  close(): void {
    this.isOpen = false
  }
  push(f: Record<string, unknown>): void {
    for (const cb of this.frameCbs) cb(f as LiveServerFrame)
  }
  end(e: LiveClose): void {
    this.isOpen = false
    for (const cb of this.closeCbs) cb(e)
  }
}

const scope = { connectionKey: 'test', hostKey: 'h', id: 's' } as unknown as ServerScope
/** That server's, held to whoever opened the file. */
const byThis = expect.objectContaining({ connectionKey: 'test', hostKey: 'h', id: 's' })

function member(handle: string, name: string, o: Record<string, unknown> = {}): Record<string, unknown> {
  return { handle, name, colour: '#7c3aed', kind: 'person', role: 'editor', away: false, cursor: null, rights: 'edit', ...o }
}
/** A caret at the start of `text` in DOC (ASCII: bytes are characters). */
const caret = (text: string) => ({ root: 'source', anchor: DOC.indexOf(text), head: DOC.indexOf(text) })
const roster = (t: ScriptedTransport, members: Record<string, unknown>[]): void =>
  act(() => t.push({ type: 'roster_event', event: { kind: 'snapshot', version: 1, members, watching: 0 } }))
const everyone = [member(SELF, 'Rosita', { self: true }), member('agent:atlas', 'Atlas', { kind: 'agent', cursor: caret('Clone it.') }), member('person:brook', 'Brook', { away: true })]

async function open(t: ScriptedTransport, o: { onCoreOff?: () => void; width?: number; scope?: ServerScope } = {}) {
  const r = render(<RoomProvider room={{ tabs: { getState: () => ({ openFileAsTab }) } } as never}><LiveEditorFile scope={o.scope ?? scope} filePath="/w/README.md" kind="markdown" roomReadOnly={null} onCoreOff={o.onCoreOff ?? (() => undefined)} width={o.width ?? 1440} createTransport={() => t} /></RoomProvider>)
  await waitFor(() => expect(screen.getByTestId('ed-live-file').dataset.liveState).toBe('live'))
  return r
}
const status = (): string => document.querySelector('.ed-status')?.textContent ?? ''

beforeEach(() => {
  post.mockClear()
  window.localStorage.clear()
})
afterEach(() => cleanup())

describe('alone and with others', () => {
  it('alone: no chip and no stack, the text is the live text, all changes saved', async () => {
    const t = new ScriptedTransport()
    await open(t)
    roster(t, [member(SELF, 'Rosita', { self: true })])
    expect(screen.queryByTestId('lv-state')).toBeNull()
    expect(screen.queryByTestId('lv-stack')).toBeNull()
    expect(screen.getByTestId('editor-tab').getAttribute('data-mode')).toBe('write')
    await waitFor(() => expect(status()).toContain('All changes saved'))
    expect(status()).toContain('words')
  })

  it('an agent here: the Live chip, you first in the stack with no away people, and the panel opens with Here and Away', async () => {
    const t = new ScriptedTransport()
    await open(t)
    roster(t, everyone)
    expect((await screen.findByTestId('lv-state')).textContent).toBe('Live')
    const stack = screen.getByTestId('lv-stack')
    expect([...stack.querySelectorAll('[data-lv-stack-item]')].map((e) => e.getAttribute('title'))).toEqual(['You', 'Atlas (agent): follow it'])
    const panel = await screen.findByTestId('ed-live-panel')
    expect(within(panel).getByTestId('ed-live-tab-count').textContent).toBe('2')
    expect(within(panel).getByTestId('lv-watching-count').textContent).toBe('2')
    expect(within(panel).getByTestId('lv-away-count').textContent?.trim()).toBe('1')
    expect(within(panel).getByTestId('lv-person-agent:atlas').textContent).toContain('in Setup')
    expect(within(panel).getByTestId('lv-person-person:brook').textContent).toContain('not in the file now')
    expect(within(panel).getByTestId('ed-undo-tip').textContent).toContain('⌘Z undoes only your own edits.')
  })
})

describe('disconnected', () => {
  it('says so once, greys the people, strikes the count, turns Live edits off and keeps the words on this computer', async () => {
    const t = new ScriptedTransport()
    await open(t)
    roster(t, everyone)
    await screen.findByTestId('ed-live-panel')
    t.down = true
    act(() => t.end({ reason: 'network', retry: true }))
    const bar = await screen.findByTestId('ed-save-notice')
    expect(bar.getAttribute('data-kind')).toBe('live:connection:reconnecting')
    expect(bar.textContent).toContain(`Connection lost; ${PRODUCT_NAME} keeps trying.`)
    expect(screen.getByTestId('editor-tab').hasAttribute('data-offline')).toBe(true)
    expect(screen.getByTestId('lv-state').textContent).toBe('Reconnecting')
    expect(screen.getByTestId('ed-live-tab-count').hasAttribute('data-stale')).toBe(true)
    expect(screen.getByTestId('lv-section-watching').textContent).toContain('Last seen')
    expect(screen.getByTestId('lv-person-agent:atlas').textContent).toContain('last seen in Setup')
    expect(screen.getByTestId('ed-live-edits-open').getAttribute('aria-disabled')).toBe('true')
    expect(screen.getByTestId('ed-live-edits-open').getAttribute('title')).toBe('Back online to use this')
    expect(screen.queryByTestId('lv-sentence')).toBeNull()
    expect(status()).toContain('Not connected')
    expect(bar.textContent).toContain('What you type stays only in this window until you’re back online. Keep it open.')
    expect(status()).not.toMatch(/saved/i)
  })
})

describe('an outside save merged in', () => {
  it('shows the merged bar; Use their version calls the route with the save’s rev, then offers Undo', async () => {
    const t = new ScriptedTransport()
    await open(t)
    act(() => t.push({ type: 'outside_save', at_ms: 5, doc: 'd', outcome: 'ingested', rev: 41 }))
    const bar = await screen.findByTestId('ed-save-notice')
    expect(bar.textContent).toContain(`Saved outside ${PRODUCT_NAME}. Its changes are merged in.`)
    await waitFor(() => expect(status()).toContain('Merged · All changes saved'))
    fireEvent.click(within(bar).getByText('Use their version'))
    await waitFor(() => expect(post).toHaveBeenCalledWith(byThis, 'docs/use-theirs', { path: '/w/README.md', rev: 41 }))
    await waitFor(() => expect(screen.getByTestId('ed-save-notice').textContent).toContain(`Using the version saved outside ${PRODUCT_NAME}.`))
    expect(within(screen.getByTestId('ed-save-notice')).getByText('Undo')).toBeTruthy()
  })

  it('theirs_gone says K2 no longer has that save', async () => {
    post.mockImplementationOnce(async () => {
      throw Object.assign(new Error('gone'), { status: 409, code: 'theirs_gone' })
    })
    const t = new ScriptedTransport()
    await open(t)
    act(() => t.push({ type: 'outside_save', at_ms: 5, doc: 'd', outcome: 'ingested', rev: 41 }))
    fireEvent.click(within(await screen.findByTestId('ed-save-notice')).getByText('Use their version'))
    await waitFor(() => expect(screen.getByTestId('ed-save-notice').textContent).toContain(`${PRODUCT_NAME} no longer has the text of that save.`))
  })

  it('missing: Save it again writes the live text as a new file', async () => {
    const t = new ScriptedTransport()
    await open(t)
    act(() => t.push({ type: 'outside_save', at_ms: 6, doc: 'd', outcome: 'missing' }))
    const bar = await screen.findByTestId('ed-save-notice')
    expect(bar.textContent).toContain(`README.md was deleted or moved outside ${PRODUCT_NAME}.`)
    await waitFor(() => expect(status()).toContain('Not saved: the file was deleted or moved'))
    fireEvent.click(within(bar).getByText('Save it again'))
    await waitFor(() => expect(post).toHaveBeenCalledWith(byThis, 'fs/write-file', { path: '/w/README.md', content: DOC, expect: 'absent' }))
    await waitFor(() => expect(screen.queryByTestId('ed-save-notice')).toBeNull())
  })
})

describe('edits paused', () => {
  it('declined: opens in Read, Write off with why, and the status line never says saved', async () => {
    const t = new ScriptedTransport()
    await open(t)
    act(() => t.push({ type: 'outside_save', at_ms: 7, doc: 'd', outcome: 'declined', code: 'not_text', message: 'It isn’t UTF-8 text' }))
    expect((await screen.findByTestId('ed-save-notice')).textContent).toContain('Live edits are paused. This is the last good version.')
    await waitFor(() => expect(screen.getByTestId('editor-tab').getAttribute('data-mode')).toBe('read'))
    expect(screen.getByTestId('lv-state').textContent).toBe('Edits paused')
    expect(status()).toContain('Not saved: live edits are paused')
  })
})

describe('guard: saving the live text again never replaces a file you weren’t asked about', () => {
  const PATH = '/w/README.md'
  /** The file on the server, with `fs/write-file`'s own check; and any beside it. */
  let disk: string | null = null
  const beside = new Map<string, string>()
  let broken: Error | null = null
  const kind = (): string | null => screen.queryByTestId('ed-save-notice')?.getAttribute('data-kind')?.replace('live:', '') ?? null
  const press = (label: string): void => void fireEvent.click(within(screen.getByTestId('ed-save-notice')).getByText(label))
  const declined = (t: ScriptedTransport): void => act(() => t.push({ type: 'outside_save', at_ms: 7, doc: 'd', outcome: 'declined', code: 'not_utf8', message: 'It isn’t UTF-8 text' }))
  beforeEach(() => {
    beside.clear()
    broken = null
    post.mockImplementation(async (_s: unknown, route: string, b?: unknown) => {
      const w = b as { path: string; content: string; expect?: string }
      if (route !== 'fs/write-file') return { ok: true, route }
      if (broken) throw broken
      if (w.path !== PATH) {
        const there = beside.get(w.path)
        if (there !== undefined && w.expect === 'absent') throw new DaemonHttpError('conflict', 409, 'file_exists', null, { error: 'conflict', code: 'file_exists', current: { sha256: await sha256Hex(there) } })
        beside.set(w.path, w.content)
        return { ok: true }
      }
      const now = disk
      const refuse = (code: string, current?: object): never => {
        throw new DaemonHttpError('conflict', 409, code, null, { error: 'conflict', code, ...(current ? { current } : {}) })
      }
      if (now === null && w.expect && w.expect !== 'absent') refuse('file_missing')
      if (now !== null && w.expect === 'absent') refuse('file_exists', { sha256: await sha256Hex(now) })
      if (now !== null && w.expect && w.expect !== (await sha256Hex(now))) refuse('file_changed', { sha256: await sha256Hex(now) })
      disk = w.content
      return { ok: true }
    })
  })
  afterEach(() => void post.mockImplementation(async (_s: unknown, route: string) => ({ ok: true, route })))

  it('declined: Restore this version asks before it replaces the file, and Cancel leaves it', async () => {
    const t = new ScriptedTransport()
    await open(t)
    disk = 'their save'
    declined(t)
    await waitFor(() => expect(kind()).toBe('declined'))
    press('Restore this version')
    await waitFor(() => expect(kind()).toBe('save-refused'))
    expect(post).toHaveBeenLastCalledWith(byThis, 'fs/write-file', { path: PATH, content: DOC, expect: await sha256Hex(DOC) })
    expect(disk).toBe('their save')
    // Save a copy is highlighted, replacing is last and plain, and the bar takes no focus.
    const bar = screen.getByTestId('ed-save-notice')
    const buttons = [...bar.querySelectorAll('[data-action]')]
    expect(buttons.map((b) => b.getAttribute('data-action'))).toEqual(['save-copy', 'cancel', 'replace-file'])
    const [copy, cancel, replace] = buttons.map((b) => b.className)
    expect(replace).toBe(cancel)
    expect(copy).not.toBe(cancel)
    expect(bar.contains(document.activeElement)).toBe(false)
    press('Cancel')
    await waitFor(() => expect(kind()).toBe('declined'))
    press('Restore this version')
    await waitFor(() => expect(kind()).toBe('save-refused'))
    press('Replace the file')
    await waitFor(() => expect(kind()).toBeNull())
    expect(disk).toBe(DOC)
  })

  /** A refused Restore: the bar asks. */
  async function refused(): Promise<void> {
    const t = new ScriptedTransport()
    await open(t)
    disk = 'their save'
    declined(t)
    await waitFor(() => expect(kind()).toBe('declined'))
    press('Restore this version')
    await waitFor(() => expect(kind()).toBe('save-refused'))
  }
  const actions = (): (string | null)[] => [...screen.getByTestId('ed-save-notice').querySelectorAll('[data-action]')].map((b) => b.getAttribute('data-action'))
  const words = (): string => screen.getByTestId('ed-save-notice').textContent ?? ''

  it('Save a copy keeps your text under the next free name, and the file and its choices stay', async () => {
    await refused()
    beside.set('/w/README (copy).md', 'an older copy')
    press('Save a copy')
    await waitFor(() => expect(words()).toContain('Saved your text as README (copy 2).md.'))
    expect(words()).toContain('README.md still has the other save.')
    expect(Object.fromEntries(beside)).toEqual({ '/w/README (copy).md': 'an older copy', '/w/README (copy 2).md': DOC })
    expect(disk).toBe('their save')
    expect(actions()).toEqual(['open-copy', 'cancel', 'replace-file'])
    expect(status()).toContain('Saved as a copy')
    expect(status()).not.toContain('Not saved')
    press('Open the copy')
    expect(openFileAsTab).toHaveBeenLastCalledWith('/w/README (copy 2).md')
    // Nothing is left to cancel: Done, back to the bar before.
    press('Done')
    await waitFor(() => expect(kind()).toBe('declined'))
    expect(disk).toBe('their save')
    press('Restore this version')
    await waitFor(() => expect(kind()).toBe('save-refused'))
    // Replace still expects the file it asked about.
    disk = 'a later save'
    const n = post.mock.calls.length
    press('Replace the file')
    await waitFor(() => expect(post.mock.calls.length).toBe(n + 1))
    await act(() => new Promise<void>((r) => setTimeout(r, 50)))
    expect(words()).toContain('Replace it?')
    expect(disk).toBe('a later save')
    press('Replace the file')
    await waitFor(() => expect(disk).toBe(DOC))
  })

  it('a copy that fails says why, writes nothing, and every choice stays', async () => {
    await refused()
    broken = new Error('No space left on device')
    press('Save a copy')
    await waitFor(() => expect(words()).toContain('Couldn’t save a copy: the drive is full.'))
    expect(words()).toContain('Your text is still here')
    expect(actions()).toEqual(['save-copy', 'cancel', 'replace-file'])
    expect(disk).toBe('their save')
    broken = null
    press('Save a copy')
    await waitFor(() => expect(beside.get('/w/README (copy).md')).toBe(DOC))
  })

  it('a save that lands while it asks is asked about again', async () => {
    const t = new ScriptedTransport()
    await open(t)
    disk = 'their save'
    declined(t)
    await waitFor(() => expect(kind()).toBe('declined'))
    press('Restore this version')
    await waitFor(() => expect(kind()).toBe('save-refused'))
    disk = 'a later save'
    const n = post.mock.calls.length
    press('Replace the file')
    await waitFor(() => expect(post.mock.calls.length).toBe(n + 1))
    // It asked already: only the answer says that it asks again.
    await act(async () => {
      await Promise.resolve(post.mock.results[n].value).catch(() => undefined)
      for (let i = 0; i < 10; i++) await new Promise((r) => setTimeout(r, 5))
    })
    expect(kind()).toBe('save-refused')
    expect(disk).toBe('a later save')
    press('Replace the file')
    await waitFor(() => expect(disk).toBe(DOC))
  })

  it('missing: a new file of that name is asked about, not a Retry that can’t work', async () => {
    const t = new ScriptedTransport()
    await open(t)
    disk = 'someone’s new file'
    act(() => t.push({ type: 'outside_save', at_ms: 6, doc: 'd', outcome: 'missing' }))
    await waitFor(() => expect(kind()).toBe('missing'))
    press('Save it again')
    await waitFor(() => expect(kind()).toBe('save-refused'))
    expect(disk).toBe('someone’s new file')
  })

  it('declined, then deleted: says so, and Save it again makes the file', async () => {
    const t = new ScriptedTransport()
    await open(t)
    disk = null
    declined(t)
    await waitFor(() => expect(kind()).toBe('declined'))
    press('Restore this version')
    await waitFor(() => expect(kind()).toBe('missing'))
    expect(disk).toBeNull()
    press('Save it again')
    await waitFor(() => expect(disk).toBe(DOC))
  })
})

describe('a refusal', () => {
  it('is a Changes row with Ask <holder>, which opens a message to them', async () => {
    const t = new ScriptedTransport()
    await open(t)
    roster(t, [...everyone, member('person:sam', 'Sam', { cursor: caret('A table.') })])
    act(() =>
      t.push({ type: 'verb_refused', at_ms: 9, actor: { id: 'agent:atlas', name: 'Atlas', kind: 'agent', colour: null }, client: 3, turn: null, verb: 'edit', unit: null, code: 'MPC-E301', holder: { id: 'person:sam', name: 'Sam', kind: 'person', colour: null }, claim: 'claim-2' }),
    )
    const row = (await screen.findAllByTestId('lv-change'))[0]
    expect(row.textContent).toContain('Atlas couldn’t edit Configuration: Sam is holding it')
    fireEvent.click(within(row).getByText('Ask Sam'))
    const ask = await screen.findByTestId('ed-ask')
    fireEvent.click(within(ask).getByText('Send'))
    await waitFor(() => expect(post).toHaveBeenCalledWith(byThis, 'docs/say', { path: '/w/README.md', text: 'Could you tell me when you’re done with Configuration? I’d like to edit it.', to: 'person:sam' }))
  })
})

describe('read only and live off', () => {
  it('read only opens in Read; Write is off with who can grant access; Source stays', async () => {
    const t = new ScriptedTransport({ rights: 'read', access_owner: { id: 'person:owner', name: 'Sam', kind: 'person', colour: null } })
    await open(t)
    await waitFor(() => expect(screen.getByTestId('editor-tab').getAttribute('data-mode')).toBe('read'))
    const write = screen.getByRole('radio', { name: /Write/ })
    expect(write.getAttribute('aria-disabled')).toBe('true')
    const tip = document.getElementById(write.getAttribute('aria-describedby') ?? '')
    expect(tip?.textContent).toBe('You can view this file but not edit it. Ask Sam for edit access')
    expect(screen.getByRole('radio', { name: /Source/ }).getAttribute('aria-disabled')).toBeNull()
    expect(screen.getByTestId('ed-save-notice').textContent).toContain('Read only: you can view README.md but not edit it.')
  })

  it('the core turned off mid-session hands over (the plain editor carries on)', async () => {
    const t = new ScriptedTransport()
    const onCoreOff = vi.fn()
    await open(t, { onCoreOff })
    act(() => t.end({ reason: 'closed', retry: false, code: 'core_off' }))
    await waitFor(() => expect(onCoreOff).toHaveBeenCalledTimes(1))
    expect(screen.queryByTestId('ed-save-notice')).toBeNull()
  })
})

describe('a refused open (closed before any welcome)', () => {
  class RefusingTransport extends ScriptedTransport {
    constructor(private frame: Record<string, unknown>) {
      super()
    }
    override connect(): Promise<LiveWelcome> {
      this.connects += 1
      return Promise.reject(new LiveConnectError(parseClose(this.frame)))
    }
  }
  const WHY = '.k2/vault/page.html is in the vault folder; it is never a live doc'
  const refusal = { type: 'closed', reason: 'declined', retry: false, code: 'protected', message: WHY }

  it('the preview asks the host for the file as read (null, never the empty live text), and the notice says the real reason', async () => {
    const asked: (string | null)[] = []
    const t = new RefusingTransport(refusal)
    render(
      <LiveEditorFile
        scope={scope}
        filePath="/w/.k2/vault/page.html"
        kind="code"
        roomReadOnly={null}
        onCoreOff={() => undefined}
        renderPreview={(text) => {
          asked.push(text)
          return <div data-testid="pv">{text ?? '<h1>the page as read</h1>'}</div>
        }}
        width={1440}
        createTransport={() => t}
      />,
    )
    await waitFor(() => expect(screen.getByTestId('ed-live-file').dataset.liveState).toBe('closed'))
    expect(screen.getByTestId('ed-save-notice').textContent).toContain(`This file can’t be edited live: ${WHY}.`)
    expect(screen.getByTestId('ed-save-notice').textContent).not.toContain('too large, or not text')
    fireEvent.click(screen.getByRole('radio', { name: /Preview/ }))
    expect((await screen.findByTestId('pv')).textContent).toBe('<h1>the page as read</h1>')
    expect(asked.length).toBeGreaterThan(0)
    expect(asked.every((a) => a === null)).toBe(true)
    expect(t.connects).toBe(1)
  })

  it('tells the host, once, with the daemon’s code and words', async () => {
    const onRefused = vi.fn()
    const t = new RefusingTransport(refusal)
    render(<LiveEditorFile scope={scope} filePath="/w/.k2/vault/page.html" kind="code" roomReadOnly={null} onCoreOff={() => undefined} onRefused={onRefused} width={1440} createTransport={() => t} />)
    await waitFor(() => expect(onRefused).toHaveBeenCalledTimes(1))
    expect(onRefused.mock.calls[0][0]).toEqual({ reason: 'declined', code: 'protected', message: WHY })
  })

  it('a not_found close before the welcome (no file there yet) is handed to the host too', async () => {
    const onRefused = vi.fn()
    const t = new RefusingTransport({ type: 'closed', reason: 'not_found', retry: false })
    render(<LiveEditorFile scope={scope} filePath="/w/Untitled" kind="code" roomReadOnly={null} onCoreOff={() => undefined} onRefused={onRefused} width={1440} createTransport={() => t} />)
    await waitFor(() => expect(onRefused).toHaveBeenCalledTimes(1))
    expect(onRefused.mock.calls[0][0]).toEqual({ reason: 'not_found' })
    expect(t.connects).toBe(1)
  })

  it('a not_found close after the welcome stays a closed session (not handed back)', async () => {
    const onRefused = vi.fn()
    const t = new ScriptedTransport()
    render(<LiveEditorFile scope={scope} filePath="/w/page.txt" kind="code" roomReadOnly={null} onCoreOff={() => undefined} onRefused={onRefused} width={1440} createTransport={() => t} />)
    await waitFor(() => expect(screen.getByTestId('ed-live-file').dataset.liveState).toBe('live'))
    act(() => t.end({ reason: 'not_found', retry: false }))
    await waitFor(() => expect(screen.getByTestId('ed-live-file').dataset.liveState).toBe('closed'))
    expect(onRefused).not.toHaveBeenCalled()
  })

  it('a live file that closes declined later is handed back too, and its preview is the file as read', async () => {
    const onRefused = vi.fn()
    const asked: (string | null)[] = []
    const t = new ScriptedTransport()
    render(
      <LiveEditorFile
        scope={scope}
        filePath="/w/page.html"
        kind="code"
        roomReadOnly={null}
        onCoreOff={() => undefined}
        onRefused={onRefused}
        renderPreview={(text) => {
          asked.push(text)
          return <div data-testid="pv">{text ?? 'the page as read'}</div>
        }}
        width={1440}
        createTransport={() => t}
      />,
    )
    await waitFor(() => expect(screen.getByTestId('ed-live-file').dataset.liveState).toBe('live'))
    act(() => t.end({ reason: 'declined', retry: false, code: 'too_large' }))
    await waitFor(() => expect(screen.getByTestId('ed-live-file').dataset.liveState).toBe('closed'))
    expect(screen.getByTestId('ed-save-notice').textContent).toContain('This file can’t be edited live: it’s too large.')
    await waitFor(() => expect(onRefused).toHaveBeenCalledTimes(1))
    expect(onRefused.mock.calls[0][0]).toEqual({ reason: 'declined', code: 'too_large' })
    asked.length = 0
    fireEvent.click(screen.getByRole('radio', { name: /Preview/ }))
    expect((await screen.findByTestId('pv')).textContent).toBe('the page as read')
    expect(asked.every((a) => a === null)).toBe(true)
  })

  it('any other close draws the preview from the file as read, never the live text', async () => {
    const onRefused = vi.fn()
    const asked: (string | null)[] = []
    const t = new ScriptedTransport()
    render(
      <LiveEditorFile
        scope={scope}
        filePath="/w/page.html"
        kind="code"
        roomReadOnly={null}
        onCoreOff={() => undefined}
        onRefused={onRefused}
        renderPreview={(text) => {
          asked.push(text)
          return <div data-testid="pv">{text ?? 'the page as read'}</div>
        }}
        width={1440}
        createTransport={() => t}
      />,
    )
    await waitFor(() => expect(screen.getByTestId('ed-live-file').dataset.liveState).toBe('live'))
    act(() => t.end({ reason: 'kicked', retry: false }))
    await waitFor(() => expect(screen.getByTestId('ed-live-file').dataset.liveState).toBe('closed'))
    asked.length = 0
    fireEvent.click(screen.getByRole('radio', { name: /Preview/ }))
    expect((await screen.findByTestId('pv')).textContent).toBe('the page as read')
    expect(asked.every((a) => a === null)).toBe(true)
    expect(onRefused).not.toHaveBeenCalled()
  })
})
