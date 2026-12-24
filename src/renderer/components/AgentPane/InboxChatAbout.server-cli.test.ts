// @vitest-environment jsdom
// "Chat about this" and its "Save for later" name the command of the server
// the agent is on, as that server's `/boot-status` said it, never this
// app's. This app is a K5 build here.
import { beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  posts: [] as Array<{ route: string; body: Record<string, unknown> }>,
  onEnsure: null as null | (() => void),
  saved: [] as Array<{ quotes: Array<{ text: string }> }>,
}))
vi.mock('@/lib/brand', async (orig) => ({ ...(await orig<typeof import('@/lib/brand')>()), CLI_NAME: 'k5', PRODUCT_NAME: 'K5' }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => ({})),
  daemonCliPost: vi.fn(async (_scope: unknown, route: string, body: Record<string, unknown>) => {
    h.posts.push({ route, body })
    if (route === 'workspace/ensure-pinned-chat') {
      h.onEnsure?.()
      return { sessionId: 's-1' }
    }
    return { success: true, target_session_id: 's-1', attempts: 1, reason: null, hint: null }
  }),
}))
vi.mock('@/lib/prompt-stash/compose', () => ({ stashChordLabel: () => '', stashSourceFor: vi.fn(async () => ({})) }))
vi.mock('@/stores/prompt-stash', () => ({
  saveToStash: vi.fn(async (r: { quotes: Array<{ text: string }> }) => {
    h.saved.push(r)
    return { status: 'saved' }
  }),
}))

import { noteAcceptedBootStatus } from '@/components/ConnectionGate'
import { primaryScope, scopeForHost } from '@/kessel/server-scope'
import { BRAND_IS_OURS } from '@/lib/hosts'
import { resetServerCliForTests } from '@/lib/server-cli'
import { activeHostKey, useConnectHostStore, type ActiveHost, type ConnectHost } from '@/stores/connect-host'
import { saveInboxChatAboutForLater, sendInboxChatAbout } from './InboxChatAboutDialog'

const host = (hostname: string): ConnectHost => ({
  id: `id-${hostname}`, label: hostname, hostname, port: 443, secure: true, username: 'ana', token: 'tok', remember: true, lastConnectedAt: null,
})
const ALICE = host('alice.k2.dev')
const NEWBOX = host('newbox.k5.dev')
const FULL = { view: 'full', version: '0.47.7', protocol: 1, phase: 'ready', features: [] }
const PARTIAL = { view: 'compat', version: '0.47.7', protocol: 1, phase: 'ready', features: [] }
/** What a server that says nothing is taken to have (a brand that isn't
 *  ours: its own command, here this build's). */
const UNREPORTED = BRAND_IS_OURS ? 'k2' : 'k5'

/** The window is on `h`, and its `/boot-status` was read when given. */
function on(h: ActiveHost, body?: Record<string, unknown>): void {
  useConnectHostStore.setState({ activeHost: h })
  if (body) noteAcceptedBootStatus(body as never, { isRemote: h !== 'local', appVersion: '0.47.7', tokenSent: true, asked: activeHostKey(h) })
}

const TRAY = { kind: 'tray' as const, id: 'pkg-1', title: 'Build failed' }
const MAIL = { kind: 'hosted' as const, id: 'm-1', title: 'Hello' }

/** The `Open:` line of a tray note, a mail note and a stashed tray note. */
async function lines(scope = primaryScope()): Promise<string[]> {
  h.posts.length = 0
  h.saved.length = 0
  for (const stamp of [TRAY, MAIL]) await sendInboxChatAbout({ scope, activate: null, projectPath: '/ws', workspaceId: null, stamp, note: 'n' })
  await saveInboxChatAboutForLater({ scope, projectPath: '/ws', stamp: TRAY, note: 'n' })
  const texts = [...h.posts.filter((p) => p.route === 'terminal/send-message').map((p) => String(p.body.text)), h.saved[0].quotes[0].text]
  return texts.map((t) => t.split('\n')[1])
}
const want = (cli: string): string[] => [`Open: ${cli} inbox read pkg-1`, `Open: ${cli} mail read m-1`, `Open: ${cli} inbox read pkg-1`]

beforeEach(() => {
  resetServerCliForTests()
  h.onEnsure = null
  useConnectHostStore.setState({ hosts: [ALICE, NEWBOX], activeHost: 'local' })
})

describe('the command in a line for an agent', () => {
  it('a server that reports k2 gets k2, one that reports k5 gets k5', async () => {
    on(ALICE, { ...FULL, productName: 'K2', cliName: 'k2' })
    expect(await lines()).toEqual(want('k2'))
    on(NEWBOX, { ...FULL, productName: 'K5', cliName: 'k5' })
    expect(await lines()).toEqual(want('k5'))
  })

  it('a server that reports none (an older one), or an odd one, gets the command every server of ours takes', async () => {
    on(ALICE, FULL)
    expect(await lines()).toEqual(want(UNREPORTED))
    for (const odd of ['k5; rm', '', 'K5', 7, null]) {
      // Known before: an odd one forgets it.
      on(ALICE, { ...FULL, cliName: 'k5' })
      on(ALICE, { ...FULL, cliName: odd })
      expect(await lines(), String(odd)).toEqual(want(UNREPORTED))
    }
  })

  it('right after a switch, before the new server answered, the last server\'s command is not used; back again it is known', async () => {
    on(NEWBOX, { ...FULL, cliName: 'k5' })
    on(ALICE)
    expect(await lines()).toEqual(want(UNREPORTED))
    on(NEWBOX)
    expect(await lines()).toEqual(want('k5'))
  })

  it('a switch while the chat is being opened: the line has the command of the server it is sent to', async () => {
    on(ALICE, { ...FULL, cliName: 'k2' })
    on(NEWBOX, { ...FULL, cliName: 'k5' })
    h.onEnsure = () => on(ALICE)
    h.posts.length = 0
    await sendInboxChatAbout({ scope: primaryScope(), activate: null, projectPath: '/ws', workspaceId: null, stamp: TRAY, note: 'n' })
    expect(String(h.posts[1].body.text)).toContain('Open: k2 inbox read pkg-1')
  })

  it('a stranger\'s view, which has no names, forgets nothing; a full body without them does', async () => {
    on(NEWBOX, { ...FULL, cliName: 'k5' })
    on(NEWBOX, PARTIAL)
    expect(await lines()).toEqual(want('k5'))
    on(NEWBOX, FULL)
    expect(await lines()).toEqual(want(UNREPORTED))
  })

  it('a room on another server takes that server\'s, not the window\'s', async () => {
    on(NEWBOX, { ...FULL, cliName: 'k5' })
    on(ALICE, { ...FULL, cliName: 'k2' })
    expect(await lines(scopeForHost('https://newbox.k5.dev:443/'))).toEqual(want('k5'))
    expect(await lines()).toEqual(want('k2'))
  })
})
