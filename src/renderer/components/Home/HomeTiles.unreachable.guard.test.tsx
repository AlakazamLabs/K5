// @vitest-environment jsdom
// guard: entries that can't be reached now (an agent whose server is
// offline, an agent gone from its server, a person or channel whose server
// isn't answering), as tiles and as rows, fail loud:
//   - only the picture fades: the server pill and the name keep 4.5:1 in
//     all four looks (checked here from the looks' own tokens);
//   - the tip and the accessible name say why ("Depot is offline", "gone
//     from Studio", "Harbor can’t be reached"), in the rows' own words, and
//     never offer "Open"; an entry that opens still says so;
//   - a gone agent's tile keeps its server's pill, so the names share one
//     line.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render, renderHook } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/components/AgentStatus/useAgentStatus', async (orig) => ({
  ...(await orig<object>()),
  useAgentStatus: () => ({ heartbeat: false, live: null, working: false, status: 'idle', title: 'Idle', workingTitle: '' }),
}))
vi.mock('@/stores/unread', async (orig) => ({ ...(await orig<object>()), useWorkspaceThreadUnread: () => null }))
vi.mock('@/components/Sidebar/ProjectAvatar', async (orig) => ({ ...(await orig<object>()), default: ({ projectName }: { projectName: string }) => <span data-k2-avatar="" data-tile-avatar="letter">{projectName.charAt(0)}</span> }))
const chat = vi.hoisted(() => ({ statusError: 'unreachable' as string | null }))
vi.mock('@/stores/home-chat', async (orig) => {
  const real = await orig<typeof import('@/stores/home-chat')>()
  return {
    ...real,
    refreshHomeChatPeople: vi.fn(async () => undefined),
    useHomeChatHost: () => ({ status: { on: true, reason: null, flags: {} }, statusError: chat.statusError, summary: { chat: 'live', convs: [] }, people: null, peopleAt: 0, link: true, dms: {}, notify: {}, pushPrefs: null }),
  }
})

import { HomeTileGrid } from './HomeTiles'
import { unreachableWhy, useOtherRowFacts } from './other-row-facts'
import { homeChatWhy } from '@/components/HomeChat/HomeChatRow'
import { useHomesStore, type Home, type HomeRow } from '@/stores/homes'
import { useConnectHostStore } from '@/stores/connect-host'
import { useProjectsStore } from '@/stores/projects'
import { activeHomeHostKey } from '@/lib/home-address'
import { hostPool } from '@/lib/host-pool-instance'

const HERE = dirname(fileURLToPath(import.meta.url))
const read = (rel: string): string => readFileSync(join(HERE, rel), 'utf8')
const noComments = (s: string): string => s.replace(/\/\*[\s\S]*?\*\//g, ' ')

afterEach(() => {
  cleanup()
  chat.statusError = 'unreachable'
})

// ── Contrast: only the picture fades, and the inks hold 4.5:1 ──────────────

type Rgba = [number, number, number, number]
function parse(v: string): Rgba {
  const hex = v.match(/^#([0-9a-f]{6})$/i)
  if (hex) return [0, 2, 4].map((i) => parseInt(hex[1].slice(i, i + 2), 16)).concat(1) as Rgba
  const m = v.match(/^rgba?\(\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)\s*(?:,\s*([\d.]+))?\s*\)$/)
  if (!m) throw new Error(`not a colour: ${v}`)
  return [Number(m[1]), Number(m[2]), Number(m[3]), m[4] === undefined ? 1 : Number(m[4])]
}
const over = (top: Rgba, under: Rgba): Rgba => [0, 1, 2].map((i) => top[i] * top[3] + under[i] * (1 - top[3])).concat(1) as Rgba
const lum = (c: Rgba): number => {
  const ch = c.slice(0, 3).map((v) => {
    const s = v / 255
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4
  })
  return 0.2126 * ch[0] + 0.7152 * ch[1] + 0.0722 * ch[2]
}
const ratio = (a: Rgba, b: Rgba): number => {
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p)
  return (x + 0.05) / (y + 0.05)
}
/** One look's tokens, from the built stylesheet. */
function tokens(style: string, palette: string): Record<string, Rgba> {
  const css = read('../../styles.generated.css')
  const at = css.indexOf(`[data-style="${style}"][data-palette="${palette}"] {`)
  expect(at, `${style} ${palette}`).toBeGreaterThan(-1)
  const body = css.slice(at, css.indexOf('\n}', at))
  const out: Record<string, Rgba> = {}
  for (const name of ['color-bg-surface', 'color-text-primary', 'color-text-secondary', 'color-text-muted', 'color-wash-1', 'color-row-hover']) {
    const m = body.match(new RegExp(`--${name}:\\s*([^;]+);`))
    if (!m) throw new Error(`${palette}: no --${name}`)
    out[name] = parse(m[1].trim())
  }
  return out
}
const LOOKS = [
  ['glass', 'obsidian'],
  ['glass', 'veil'],
  ['terminal', 'charcoal'],
  ['terminal', 'paper'],
] as const

describe('guard: an unreachable entry fades its picture only', () => {
  it('a tile: the fade is on the picture, never the pill, the marks or the name', () => {
    const css = noComments(read('../DesktopMode/desktop-sidebar-tiles.css'))
    const dimRules = css.match(/[^{}]*\[data-tile-dimmed\][^{]*\{[^}]*\}/g) ?? []
    const fades = dimRules.filter((r) => /opacity/.test(r))
    expect(fades.map((r) => r.slice(0, r.indexOf('{')).trim())).toEqual(['.dsl-root .dsl-tile[data-tile-dimmed] [data-tile-avatar]'])
    for (const r of dimRules) expect(r, r).not.toMatch(/dsl-pic\s*\{|dsl-chip|dsl-mark|dsl-dot/)
  })

  it('a row: the fade is on its picture; the row and its name and chip keep full strength', () => {
    const src = read('../Sidebar/Sidebar.tsx')
    expect(read('../../globals.css')).toMatch(/\[data-nav-agent-row\]:not\(\[data-zen-root\] \*, \[data-k2-thread-zen\] \*\),[\s\S]{0,900}--color-text-muted: var\(--color-text-secondary\);/)
    expect(src).not.toMatch(/\$\{dimmed \? ' opacity-60' : ''\}`\}\n\s+style=\{\{\n\s+borderLeft/)
    expect(src).toContain("<div className={`flex items-center flex-shrink-0 self-center${dimmed ? ' opacity-60' : ''}`} data-agent-row-avatar=\"\">{avatar}</div>")
    expect(src).toContain("${dimmed ? 'text-[var(--color-text-secondary)]' : 'text-[var(--color-text-primary)]'}")
  })

  it.each(LOOKS)('%s %s: the name, the pill and the row chip hold 4.5:1 on their grounds', (style, palette) => {
    const t = tokens(style, palette)
    const page = t['color-bg-surface']
    const hovered = over(t['color-wash-1'], page)
    const rowHover = over(t['color-row-hover'], page)
    // The pill's words: the primary ink at 82% on the pill (the page colour).
    const pillInk = over([...t['color-text-primary'].slice(0, 3), 0.82] as Rgba, page)
    const checks: Array<[string, number]> = [
      ['tile name (secondary) on the page', ratio(t['color-text-secondary'], page)],
      ['tile name (secondary) on a hovered tile', ratio(t['color-text-secondary'], hovered)],
      ['pill words on the pill', ratio(pillInk, page)],
      ['row name (secondary) on the nav', ratio(t['color-text-secondary'], page)],
      ['row name (secondary) on a hovered row', ratio(t['color-text-secondary'], rowHover)],
      // A nav row's muted ink (its server chip) steps up to the secondary
      // tier at rest and lit (globals.css), and no longer fades with it.
      ['row chip on the nav', ratio(t['color-text-secondary'], page)],
      ['row chip on a hovered row', ratio(t['color-text-secondary'], rowHover)],
    ]
    for (const [what, r] of checks) expect(r, `${palette}: ${what} ${r.toFixed(2)}`).toBeGreaterThanOrEqual(4.5)
  })
})

// ── Words: why, never "Open" ───────────────────────────────────────────────

describe('guard: an unreachable entry says why, and never offers Open', () => {
  it('the words', () => {
    expect(unreachableWhy('offline', 'Depot')).toBe('Depot is offline')
    expect(unreachableWhy('not-found', 'Studio')).toBe('gone from Studio')
    expect(unreachableWhy('live', 'Depot')).toBeNull()
    expect(homeChatWhy({ status: { on: true }, statusError: 'x', summary: null }, 'Harbor')).toBe('Harbor can’t be reached')
    expect(homeChatWhy({ status: { on: false }, statusError: null, summary: null }, 'Harbor')).toBe('No chat on Harbor')
    expect(homeChatWhy({ status: { on: true }, statusError: null, summary: { chat: 'unavailable' } }, 'Harbor')).toBe('Chat isn’t available on Harbor')
    expect(homeChatWhy({ status: { on: true }, statusError: null, summary: { chat: 'live' } }, 'Harbor')).toBeNull()
  })

  function setup(): { home: Home; rows: HomeRow[]; here: string } {
    const here = activeHomeHostKey(useConnectHostStore.getState().activeHost)
    useConnectHostStore.setState({ connectionStatus: 'connected', hosts: [] } as never)
    useProjectsStore.setState({ projects: [{ id: 'p-docs', name: 'docs', path: '/w/docs', color: '#123456', pinned: 0, tabOrder: 0, workspaces: [{ id: 'w-docs' }] }] as never })
    const rows: HomeRow[] = [
      { address: `docs::${here}`, workspaceId: 'p-docs', label: 'docs' },
      // Not saved on this computer: its server reads offline.
      { address: 'warehouse::depot.example', workspaceId: 'r-warehouse', label: 'warehouse' },
      // On this server, its workspace gone.
      { address: `old-notes::${here}`, workspaceId: 'p-old-notes', label: 'old-notes' },
      { kind: 'person', address: 'k2:connect:jonas::harbor.example', workspaceId: null, label: 'Jonas' },
    ]
    const home: Home = { id: 'g', name: 'Studio', rows }
    useHomesStore.setState({ homes: [home], selectedId: 'g' } as never)
    return { home, rows, here }
  }
  const tile = (c: HTMLElement, address: string): HTMLElement => {
    const el = c.querySelector<HTMLElement>(`[data-home-tile="${address}"]`)
    if (!el) throw new Error(`no tile ${address}`)
    return el
  }

  it('tiles: the tip and the accessible name say why; no "Open"', () => {
    const { home, rows, here } = setup()
    const { container } = render(<HomeTileGrid home={home} rows={rows} />)
    const off = tile(container, 'warehouse::depot.example')
    expect(off.hasAttribute('data-tile-dimmed')).toBe(true)
    expect(off.getAttribute('title')).toBe('warehouse · depot.example is offline')
    expect(off.getAttribute('aria-label')).toBe('warehouse, depot.example is offline')
    const gone = tile(container, `old-notes::${here}`)
    expect(gone.hasAttribute('data-tile-dimmed')).toBe(true)
    expect(gone.getAttribute('title')).toBe('old-notes · gone from This computer')
    expect(gone.getAttribute('aria-label')).toBe('old-notes, gone from This computer')
    const person = tile(container, 'k2:connect:jonas::harbor.example')
    expect(person.hasAttribute('data-tile-dimmed')).toBe(true)
    expect(person.getAttribute('title')).toBe('Jonas · harbor.example can’t be reached')
    expect(person.getAttribute('aria-label')).toBe('Jonas, harbor.example can’t be reached')
    for (const t of [off, gone, person]) {
      expect(t.getAttribute('title')).not.toMatch(/\bOpen\b/i)
      expect(t.getAttribute('aria-label')).not.toMatch(/\bOpen\b/i)
    }
  })

  it('a person whose server answers says nothing of the kind', () => {
    chat.statusError = null
    const { home, rows } = setup()
    const { container } = render(<HomeTileGrid home={home} rows={rows} />)
    const person = tile(container, 'k2:connect:jonas::harbor.example')
    expect(person.hasAttribute('data-tile-dimmed')).toBe(false)
    expect(person.getAttribute('aria-label')).toBe('Jonas, on harbor.example')
  })

  it('rows: the same words in the row\'s tip; a row that opens still says Open', () => {
    const { here } = setup()
    const facts = (row: HomeRow) => renderHook(() => useOtherRowFacts(row)).result.current
    expect(facts({ address: 'warehouse::depot.example', workspaceId: 'r-warehouse', label: 'warehouse' }).title).toBe('depot.example is offline')
    expect(facts({ address: `old-notes::${here}`, workspaceId: 'p-old-notes', label: 'old-notes' }).title).toBe('old-notes is gone from This computer')
    // A saved server that answers: the row opens, and says so.
    const harbor = { id: 'h', label: 'Harbor', hostname: 'harbor.example', port: 443, secure: true, token: 'tok', remember: false, lastConnectedAt: null, username: 'alex' }
    useConnectHostStore.setState({ hosts: [harbor] } as never)
    hostPool.store.setState((s: { entries: Record<string, unknown> }) => ({
      entries: { ...s.entries, 'harbor.example': { hostKey: 'harbor.example', saved: true, hostId: 'h', reach: 'live', auth: 'ok', authNote: null, role: 'member', ownerKey: false, offlineStreak: 0, checkedAt: Date.now(), boot: null, presence: null, activity: null, activeProjectIds: null } },
    }) as never)
    const live = facts({ address: 'ledger::harbor.example', workspaceId: 'r-ledger', label: 'ledger' })
    expect(live.why).toBeNull()
    expect(live.title).toMatch(/\b[Oo]pen ledger\b/)
  })
})

// ── A gone tile keeps its pill ─────────────────────────────────────────────

describe('guard: a gone agent\'s tile keeps its server\'s pill', () => {
  it('the gone tile wears this server\'s pill, as its neighbour does', () => {
    const here = activeHomeHostKey(useConnectHostStore.getState().activeHost)
    useConnectHostStore.setState({ connectionStatus: 'connected', hosts: [] } as never)
    useProjectsStore.setState({ projects: [{ id: 'p-docs', name: 'docs', path: '/w/docs', color: '#123456', pinned: 0, tabOrder: 0, workspaces: [{ id: 'w-docs' }] }] as never })
    const rows: HomeRow[] = [
      { address: `docs::${here}`, workspaceId: 'p-docs', label: 'docs' },
      { address: `old-notes::${here}`, workspaceId: 'p-old-notes', label: 'old-notes' },
      { address: 'warehouse::depot.example', workspaceId: 'r-warehouse', label: 'warehouse' },
    ]
    const home: Home = { id: 'g', name: 'Studio', rows }
    useHomesStore.setState({ homes: [home], selectedId: 'g' } as never)
    const { container } = render(<HomeTileGrid home={home} rows={rows} />)
    const pill = (a: string): string | null => container.querySelector(`[data-home-tile="${a}"] [data-tile-server]`)?.textContent ?? null
    expect(pill(`docs::${here}`)).toBe('This computer')
    expect(pill(`old-notes::${here}`)).toBe('This computer')
    expect(pill('warehouse::depot.example')).toBe('depot.example')
  })
})
