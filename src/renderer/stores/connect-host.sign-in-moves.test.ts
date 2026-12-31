// `sessionEpoch`: every change of who is signed in on the window's server, or
// of which server that is, counts as one, sign-out included; a silent renewal
// of the same login and another server's sign-in don't. `onActiveHostChange`
// fires only where there is a full session to load with.
//
// One function in the store decides it (`withActiveHost`); the last part here
// reads the sources and finds anything that sets the active host without it.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))

import { readFileSync, readdirSync } from 'node:fs'
import { dirname, join, relative, sep } from 'node:path'
import { fileURLToPath } from 'node:url'
import ts from 'typescript'
import { onActiveHostChange, useConnectHostStore, type ConnectHost } from './connect-host'
import { resetSoftResyncBus, SOFT_RESYNC_COALESCE_MS, subscribeSoftResync } from '@/lib/soft-resync'

const host = (id: string, token: string, username = 'alice'): ConnectHost =>
  ({ id, label: id, hostname: `${id}.example`, port: 443, secure: true, username, token, remember: false, lastConnectedAt: null }) as ConnectHost
const A = host('a', 't-alice')
const B = host('b', 't-b')

const store = () => useConnectHostStore.getState()
const activeToken = (): string => {
  const active = store().activeHost
  if (active === 'local') throw new Error('the window is on this computer')
  return active.token
}
let fired: string[] = []
let off: () => void = () => {}
/** What `act` did: how far the count went, and how often stores reload. */
function moves(act: () => void): { count: number; reloads: number } {
  const from = store().sessionEpoch
  fired = []
  act()
  return { count: store().sessionEpoch - from, reloads: fired.length }
}

beforeEach(() => {
  useConnectHostStore.setState({ activeHost: A, hosts: [A, B], restrictedHosts: [], sessionEpoch: 0 })
  off = onActiveHostChange((next) => fired.push(next))
})
afterEach(() => {
  off()
  useConnectHostStore.setState({ activeHost: 'local', hosts: [], restrictedHosts: [], sessionEpoch: 0 })
})

describe('who is signed in on the window’s server', () => {
  it('a sign-in over another one counts, and reloads', () => {
    expect(moves(() => store().setHostToken('a', 't-bob', { signIn: true }))).toEqual({ count: 1, reloads: 1 })
  })

  it('a sign-out counts and reloads nothing; the sign-in after it counts and reloads', () => {
    expect(moves(() => store().expireSession('a'))).toEqual({ count: 1, reloads: 0 })
    expect(moves(() => store().setHostToken('a', 't-bob', { signIn: true }))).toEqual({ count: 1, reloads: 1 })
  })

  it('the open terminals hear of a sign-in after a sign-out: a refresh for the same login, its own word for another one', async () => {
    const heard: string[] = []
    subscribeSoftResync((reason) => heard.push(reason))
    try {
      store().expireSession('a')
      store().setHostToken('a', 't-bob', { signIn: true, username: 'bob' })
      expect(heard).toEqual(['next-login'])
      store().expireSession('a')
      store().setHostToken('a', 't-bob-2', { signIn: true, username: 'bob' })
      await new Promise((r) => setTimeout(r, SOFT_RESYNC_COALESCE_MS + 20))
      expect(heard).toEqual(['next-login', 'recovery-connected'])
    } finally {
      resetSoftResyncBus()
    }
  })

  it('a temporary password counts and reloads nothing; the full session after it counts and reloads', () => {
    expect(moves(() => store().setHostToken('a', 't-temp', { signIn: true, restricted: true }))).toEqual({ count: 1, reloads: 0 })
    expect(moves(() => store().setHostToken('a', 't-full', { signIn: true }))).toEqual({ count: 1, reloads: 1 })
  })

  it('to another server and back counts twice', () => {
    expect(moves(() => store().selectHost(B))).toEqual({ count: 1, reloads: 1 })
    expect(moves(() => store().selectHost(A))).toEqual({ count: 1, reloads: 1 })
  })

  it('the active entry edited to another token counts, and reloads', () => {
    expect(moves(() => expect(store().addHost({ ...A, username: 'bob', token: 't-bob' })).toBe(true))).toEqual({ count: 1, reloads: 1 })
    expect(activeToken()).toBe('t-bob')
  })

  it('the active entry edited to another login without a token counts, and reloads nothing', () => {
    expect(moves(() => expect(store().addHost({ ...A, username: 'bob', token: '' })).toBe(true))).toEqual({ count: 1, reloads: 0 })
    expect(activeToken()).toBe('')
  })
})

describe('another server, or the same one changed under the window', () => {
  const persisted = (...hosts: ConnectHost[]): string => JSON.stringify(hosts.map(({ token: _t, ...h }) => h))

  it('the active server removed: the window is on this computer, counted once', () => {
    expect(moves(() => store().removeHost('a'))).toEqual({ count: 1, reloads: 1 })
    expect(store().activeHost).toBe('local')
  })

  it('another window edits the active entry’s login: the session here is dropped, and counts', () => {
    expect(moves(() => store().applyExternalHosts(persisted({ ...A, username: 'bob' }, B)))).toEqual({ count: 1, reloads: 0 })
    expect(activeToken()).toBe('')
  })

  it('another window edits the active entry’s address: counts', () => {
    expect(moves(() => store().applyExternalHosts(persisted({ ...A, hostname: 'a2.example' }, B)))).toEqual({ count: 1, reloads: 1 })
  })

  it('the active entry edited to another address with the same token: counts', () => {
    expect(moves(() => expect(store().addHost({ ...A, port: 8443 })).toBe(true))).toEqual({ count: 1, reloads: 1 })
    expect(activeToken()).toBe('t-alice')
  })

  it('the same server picked with another login’s token counts, and reloads', () => {
    expect(moves(() => store().selectHost({ ...A, username: 'bob', token: 't-bob' }))).toEqual({ count: 1, reloads: 1 })
  })

  it('the same server picked with a token and no name to tell whose: counts', () => {
    const raw = { ...A, username: undefined }
    useConnectHostStore.setState({ activeHost: raw, hosts: [raw, B] })
    expect(moves(() => store().selectHost({ ...raw, token: 't-other' }))).toEqual({ count: 1, reloads: 1 })
  })

  it('the same server picked signed in again after a sign-out: counts', () => {
    store().expireSession('a')
    expect(moves(() => store().selectHost({ ...A, token: 't-alice2' }))).toEqual({ count: 1, reloads: 1 })
  })

  it('the same token turns out to be a temporary password’s, and is full again: each counts', () => {
    expect(moves(() => store().setHostToken('a', 't-alice', { restricted: true }))).toEqual({ count: 1, reloads: 0 })
    expect(moves(() => store().setHostToken('a', 't-alice'))).toEqual({ count: 1, reloads: 1 })
  })
})

describe('what leaves it as it is', () => {
  it('the same server picked with the same login’s renewed token', () => {
    expect(moves(() => store().selectHost({ ...A, token: 't-renewed' }))).toEqual({ count: 0, reloads: 0 })
    expect(activeToken()).toBe('t-renewed')
  })

  it('another server removed, another window’s edit of a label or of another entry, and the role’s hint', () => {
    const persistedB2 = JSON.stringify([{ ...A, label: 'Office', token: undefined }, { ...B, username: 'carol', token: undefined }])
    expect(moves(() => store().applyExternalHosts(persistedB2))).toEqual({ count: 0, reloads: 0 })
    expect(store().activeHost).toMatchObject({ label: 'Office', token: 't-alice' })
    expect(moves(() => store().setHostAccess('a', 'voice_chat'))).toEqual({ count: 0, reloads: 0 })
    expect(moves(() => store().removeHost('b'))).toEqual({ count: 0, reloads: 0 })
  })

  it('the active entry edited with the same token, or with none for the same login', () => {
    expect(moves(() => expect(store().addHost({ ...A, label: 'Office' })).toBe(true))).toEqual({ count: 0, reloads: 0 })
    expect(moves(() => expect(store().addHost({ ...A, label: 'Office 2', token: '' })).toBe(true))).toEqual({ count: 0, reloads: 0 })
    expect(activeToken()).toBe('t-alice')
  })

  it('a silent renewal of the same login', () => {
    expect(moves(() => store().setHostToken('a', 't-renewed', { silent: true }))).toEqual({ count: 0, reloads: 0 })
    expect(activeToken()).toBe('t-renewed')
  })

  it('the same token set again, and the same server picked again', () => {
    expect(moves(() => store().setHostToken('a', 't-alice', { signIn: true }))).toEqual({ count: 0, reloads: 0 })
    expect(moves(() => store().selectHost(A))).toEqual({ count: 0, reloads: 0 })
  })

  it('another server’s sign-in, sign-out or edit', () => {
    expect(moves(() => store().setHostToken('b', 't-b2', { signIn: true }))).toEqual({ count: 0, reloads: 0 })
    expect(moves(() => store().expireSession('b'))).toEqual({ count: 0, reloads: 0 })
    expect(moves(() => expect(store().addHost({ ...B, token: 't-b3' })).toBe(true))).toEqual({ count: 0, reloads: 0 })
  })
})

// ── Nothing sets the active host past `withActiveHost` ───────────────────

const RENDERER = join(dirname(fileURLToPath(import.meta.url)), '..')
const STORE = 'stores/connect-host.ts'
const DECIDED = ['activeHost', 'sessionEpoch']
/** Where the store itself starts, and the function that decides. */
const MAY = ['withActiveHost', 'useConnectHostStore', '__resetConnectHostStoreForTests']

/** The places in `text` that set `activeHost` or `sessionEpoch` past
 *  `withActiveHost`, as `file:line what`. In the store: any object that
 *  holds one. Elsewhere: any write to the store that holds one, or whose
 *  fields can't be read here. */
function pastTheFunction(file: string, text: string): string[] {
  const src = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, file.endsWith('x') ? ts.ScriptKind.TSX : ts.ScriptKind.TS)
  const out: string[] = []
  const say = (n: ts.Node, what: string): void => void out.push(`${file}:${src.getLineAndCharacterOfPosition(n.getStart()).line + 1} ${what}`)
  const decides = (e: ts.Expression): boolean => ts.isCallExpression(e) && e.expression.getText() === 'withActiveHost'
  const fields = (o: ts.ObjectLiteralExpression): void => {
    for (const p of o.properties) {
      const name = p.name && (ts.isIdentifier(p.name) || ts.isStringLiteral(p.name)) ? p.name.text : null
      if (name !== null && DECIDED.includes(name)) say(p, name)
      else if (p.name && ts.isComputedPropertyName(p.name)) say(p, 'a computed field')
    }
  }
  /** What a write hands over: objects, one of two, or what a function gives. */
  const handed = (e: ts.Expression): void => {
    if (ts.isParenthesizedExpression(e) || ts.isAsExpression(e)) return handed(e.expression)
    if (ts.isConditionalExpression(e)) return void (handed(e.whenTrue), handed(e.whenFalse))
    if (ts.isArrowFunction(e) && !ts.isBlock(e.body)) return handed(e.body)
    if (!ts.isObjectLiteralExpression(e)) return say(e, 'a write that can’t be read')
    fields(e)
    for (const p of e.properties) if (ts.isSpreadAssignment(p) && !decides(p.expression)) say(p, 'a spread that can’t be read')
  }
  const walk = (n: ts.Node): void => {
    if ((ts.isFunctionDeclaration(n) || ts.isVariableDeclaration(n)) && n.name && file === STORE && MAY.includes(n.name.getText())) {
      // The store's own start is its first object only; its actions are read.
      if (n.name.getText() === 'useConnectHostStore') return ts.forEachChild(n, actions)
      return
    }
    look(n)
    ts.forEachChild(n, walk)
  }
  const look = (n: ts.Node): void => {
    if (ts.isBinaryExpression(n) && n.operatorToken.kind === ts.SyntaxKind.EqualsToken && ts.isPropertyAccessExpression(n.left) && DECIDED.includes(n.left.name.text)) say(n, `${n.left.name.text} =`)
    if (file === STORE) {
      if (ts.isObjectLiteralExpression(n)) fields(n)
    } else if (ts.isCallExpression(n) && n.expression.getText() === 'useConnectHostStore.setState' && n.arguments[0]) handed(n.arguments[0])
  }
  /** Inside `create(...)`: the initial state may name them, actions may not. */
  let first = true
  const actions = (n: ts.Node): void => {
    if (first && ts.isObjectLiteralExpression(n)) {
      first = false
      for (const p of n.properties) ts.isPropertyAssignment(p) && p.name.getText() in { activeHost: 1, sessionEpoch: 1 } ? undefined : walk(p)
      return
    }
    ts.forEachChild(n, actions)
  }
  walk(src)
  return out
}

function sources(dir: string, out: string[] = []): string[] {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name)
    if (e.isDirectory()) sources(p, out)
    else if (/\.tsx?$/.test(e.name) && !/\.((ms|wk)?test|checks|page)\.tsx?$/.test(e.name)) out.push(p)
  }
  return out
}

describe('the active host is set through `withActiveHost` alone', () => {
  it('in every source of the app', () => {
    const past: string[] = []
    let store = 0
    for (const path of sources(RENDERER)) {
      const text = readFileSync(path, 'utf8')
      const file = relative(RENDERER, path).split(sep).join('/')
      if (file !== STORE && !text.includes('useConnectHostStore.setState')) continue
      if (file === STORE) store = text.split('withActiveHost(').length - 1
      past.push(...pastTheFunction(file, text))
    }
    expect(past).toEqual([])
    // It is there and used: its own line and the store's eight writes.
    expect(store).toBeGreaterThanOrEqual(9)
  })

  it('finds a write past it', () => {
    const inStore = (body: string): string[] => pastTheFunction(STORE, `export const useConnectHostStore = create((set, get) => ({ activeHost: 'local', sessionEpoch: 0, act: () => { ${body} } }))`)
    expect(inStore('set({ hosts: [], ...withActiveHost(get(), host, false) })')).toEqual([])
    expect(inStore('set({ activeHost: host })')).toEqual([`${STORE}:1 activeHost`])
    expect(inStore('const p = { activeHost, hosts }; set(p)')).toEqual([`${STORE}:1 activeHost`])
    expect(inStore('set({ ...withActiveHost(get(), host, false), sessionEpoch: 3 })')).toEqual([`${STORE}:1 sessionEpoch`])
    expect(inStore('get().activeHost = host')).toEqual([`${STORE}:1 activeHost =`])
    const other = (body: string): string[] => pastTheFunction('lib/x.ts', body)
    expect(other(`useConnectHostStore.setState({ connectionStatus: 'connected' }); f({ activeHost: 'local' })`)).toEqual([])
    expect(other('useConnectHostStore.setState((s) => ({ activeHost: s.hosts[0] }))')).toEqual(['lib/x.ts:1 activeHost'])
    expect(other('useConnectHostStore.setState(patch)')).toEqual(['lib/x.ts:1 a write that can’t be read'])
    expect(other('useConnectHostStore.setState({ ...patch })')).toEqual(['lib/x.ts:1 a spread that can’t be read'])
  })
})
