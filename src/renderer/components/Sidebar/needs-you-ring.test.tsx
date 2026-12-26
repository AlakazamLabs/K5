// @vitest-environment jsdom
//
// The needs-you ring: an agent that needs you wears a steady ring around its
// avatar, on its nav row (Agents and Home), slim or open.
//   - The row carries `data-needs-you` exactly when its status cluster shows
//     the needs-you triangle: both come from one read of the status.
//   - One helper (`showsNeedsYouRing`) decides the ring everywhere, so a
//     later "another agent is on it" state turns it off in one place.
//   - The styles key on the attribute: no `:has()`, nothing moves, and
//     Terminal draws the avatar's cut square grown by 3px.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { act, cleanup, render } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => ({})),
  daemonCliPost: vi.fn(async () => ({})),
  withHostCliSlot: async <T,>(_scope: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))
vi.mock('@/lib/daemon-settings', () => ({
  settingsGet: vi.fn(async () => ({})),
  settingsUpdate: vi.fn(async () => undefined),
}))
vi.mock('@/lib/context-menu', () => ({ showContextMenu: vi.fn(async () => null) }))
vi.mock('./ProjectAvatar', () => ({ default: () => <span data-test-avatar="" /> }))

import { AgentRowStatus, AgentRowButton } from './Sidebar'
import { __resetActivityForTests, __seedActivityForTests, type ActivityWorkspace } from '@/stores/activity'
import { primaryScope } from '@/kessel/server-scope'
import { agentStatus, showsNeedsYouRing, type AgentRollupInput } from '@/lib/agent-status'
import { grokAgentStatus, homeRowShowsNeedsYouRing, remoteAgentStatus } from '@/lib/home-agent-status'
import { rollupShowsNeedsYouRing } from '@/components/AgentStatus/useNeedsYouRing'
import type { RowStatusKind } from '@/lib/home-status'
import type { ProjectWithWorkspaces } from '@/stores/projects'

const dir = dirname(fileURLToPath(import.meta.url))
const repo = join(dir, '..', '..', '..', '..')
const read = (p: string): string => readFileSync(join(repo, p), 'utf8')
const strip = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, ' ')

afterEach(() => {
  cleanup()
  __resetActivityForTests()
})

const PROJECT = { projectId: 'p-ring', path: '/w/ring' }
const counts = (c: Partial<Record<'working' | 'waiting' | 'monitoring' | 'unverifiable' | 'idle', number>>) => ({
  working: 0, waiting: 0, monitoring: 0, unverifiable: 0, idle: 0, ...c,
})

/** Rollups the daemon sends, and whether each one needs you. */
const CASES: Array<{ name: string; rollup: Omit<ActivityWorkspace, 'projectId' | 'workspacePath' | 'since'>; needsYou: boolean }> = [
  { name: 'waiting', rollup: { display: 'waiting', counts: counts({ waiting: 1 }), live: 1, busy: 0 }, needsYou: true },
  { name: 'waiting while working', rollup: { display: 'waiting', counts: counts({ waiting: 1, working: 1 }), live: 2, busy: 1 }, needsYou: true },
  { name: 'working', rollup: { display: 'working', counts: counts({ working: 1 }), live: 1, busy: 1 }, needsYou: false },
  { name: 'monitoring', rollup: { display: 'monitoring', counts: counts({ monitoring: 1 }), live: 1, busy: 0 }, needsYou: false },
  { name: 'no update', rollup: { display: 'unverifiable', counts: counts({ unverifiable: 1 }), live: 1, busy: 0 }, needsYou: false },
  { name: 'idle and live', rollup: { display: 'idle', counts: counts({ idle: 1 }), live: 1, busy: 0 }, needsYou: false },
]

function seed(rollup: (typeof CASES)[number]['rollup']): void {
  __seedActivityForTests(primaryScope(), {
    supported: true,
    workspaces: [{ projectId: PROJECT.projectId, workspacePath: PROJECT.path, since: null, ...rollup } as ActivityWorkspace],
  })
}

function renderRow(): HTMLElement {
  const { container } = render(
    <AgentRowStatus
      projectId={PROJECT.projectId}
      path={PROJECT.path}
      index={0}
      row={{ isActive: false, color: '#888888', avatar: <span />, name: 'Sample', onClick: () => {}, onContextMenu: () => {} }}
    />,
  )
  return container.querySelector<HTMLElement>('[data-agent-row]')!
}

const showsTriangle = (row: HTMLElement): boolean =>
  row.querySelector('[data-slot="status"][data-agent-status="needs-you"] path[data-status-shape="triangle"]') !== null

describe('the row wears the ring exactly when its triangle shows needs you', () => {
  for (const c of CASES) {
    it(`guard: ${c.name}`, () => {
      seed(c.rollup)
      const row = renderRow()
      expect(showsTriangle(row)).toBe(c.needsYou)
      expect(row.hasAttribute('data-needs-you')).toBe(c.needsYou)
      // The ring sits on the avatar's box.
      expect(row.querySelector(':scope > [data-agent-row-avatar]')).not.toBeNull()
    })
  }

  it('guard: the ring follows the status live, on and off with the triangle', () => {
    seed(CASES[2].rollup)
    const row = renderRow()
    expect([showsTriangle(row), row.hasAttribute('data-needs-you')]).toEqual([false, false])
    act(() => seed(CASES[0].rollup))
    expect([showsTriangle(row), row.hasAttribute('data-needs-you')]).toEqual([true, true])
    act(() => seed(CASES[2].rollup))
    expect([showsTriangle(row), row.hasAttribute('data-needs-you')]).toEqual([false, false])
  })

  it('guard: the ring sits on the avatar\'s own box, centred, so a taller line can\'t stretch it', () => {
    const row = render(
      <AgentRowButton isActive={false} needsYou color="#888888" avatar={<span />} name="Sample" onClick={() => {}} onContextMenu={() => {}} />,
    ).container.querySelector<HTMLElement>('[data-agent-row]')!
    const box = row.querySelector<HTMLElement>(':scope > [data-agent-row-avatar]')!
    expect(box.className.split(/\s+/)).toContain('self-center')
    expect(box.className.split(/\s+/)).toContain('flex-shrink-0')
  })

  it('guard: a selected needs-you row keeps its selected look; the attribute alone adds the ring and the bar\'s colour', () => {
    const plain = render(
      <AgentRowButton isActive color="#888888" avatar={<span />} name="Sample" onClick={() => {}} onContextMenu={() => {}} />,
    ).container.querySelector<HTMLElement>('[data-agent-row]')!
    const ny = render(
      <AgentRowButton isActive needsYou color="#888888" avatar={<span />} name="Sample" onClick={() => {}} onContextMenu={() => {}} />,
    ).container.querySelector<HTMLElement>('[data-agent-row]')!
    expect(ny.getAttribute('data-needs-you')).toBe('')
    expect(plain.hasAttribute('data-needs-you')).toBe(false)
    expect(ny.className).toBe(plain.className)
    expect(ny.getAttribute('style')).toBe(plain.getAttribute('style'))
    expect(ny.getAttribute('aria-current')).toBe('true')
  })

  it('guard: the needs-you bar is the selected row\'s own bar, coloured by state', () => {
    const bar = (isActive: boolean): string => {
      const row = render(<AgentRowButton isActive={isActive} needsYou color="#888888" avatar={<span />} name="Sample" onClick={() => {}} onContextMenu={() => {}} />).container.querySelector<HTMLElement>('[data-agent-row]')!
      expect(row.querySelector('[data-row-bar]')).toBeNull()
      return row.getAttribute('style')!
    }
    expect(bar(true)).toMatch(/border-left:\s*2px solid var\(--row-bar, (#888888|rgb\(136, 136, 136\))\)/)
    expect(bar(false)).toMatch(/border-left:\s*2px solid var\(--row-bar, transparent\)/)
    const css = strip(read('src/renderer/globals.css'))
    // One rule sets it, to the ring's colour, on the nav's rows: not the Active list, not a tile, not a Garden.
    expect(Array.from(css.matchAll(/([^{}]*)\{([^{}]*--row-bar:[^{}]*)\}/g)).map((m) => [m[1].trim(), m[2].trim()])).toEqual([
      ['[data-nav-agent-row][data-needs-you]:not([data-zen-root] *)', '--row-bar: var(--ny-edge);'],
    ])
  })
})

describe('Home\'s status word and its open row agree for other servers\' agents and Grok Bots', () => {
  const KINDS: RowStatusKind[] = ['working', 'permission', 'monitoring', 'unverifiable', 'review', 'idle', 'live', 'starting', 'offline', 'signing-in', 'sign-in', 'no-access', 'checking', 'not-found']
  const row = { address: 'k2::agent@other.example', workspaceId: 'w-1' } as Parameters<typeof remoteAgentStatus>[0]['row']

  it('guard: the ring only for Home\'s "Needs you" status, the open row\'s triangle on the same summary', () => {
    for (const kind of KINDS) expect([kind, homeRowShowsNeedsYouRing({ kind })]).toEqual([kind, kind === 'permission'])
    // What the server's summary says, as the rail's status word and as the
    // open row's cluster: the same answer.
    const sums = [
      { display: 'waiting', status: 'permission', counts: { waiting: 1 } },
      { display: 'working', status: 'working', counts: { working: 1 } },
      { display: 'monitoring', status: 'working', counts: { monitoring: 1 } },
      { status: 'permission' },
      { status: 'working' },
    ] as const
    for (const sum of sums) {
      const kind: RowStatusKind = (sum as { display?: string }).display === 'waiting' || (!('display' in sum) && sum.status === 'permission') ? 'permission' : 'working'
      const view = remoteAgentStatus({ status: { kind, label: '', people: [] }, row, activity: [{ workspaceId: 'w-1', ...sum } as never], room: null })
      expect([sum, homeRowShowsNeedsYouRing({ kind })]).toEqual([sum, showsNeedsYouRing(view)])
    }
    // A Grok Bot's states, as its open row draws them and as its Home status.
    const grokKind = { working: 'working', 'needs-you': 'permission', idle: 'idle', 'not-running': 'idle' } as const
    for (const [state, kind] of Object.entries(grokKind)) {
      expect([state, homeRowShowsNeedsYouRing({ kind })]).toEqual([state, showsNeedsYouRing(grokAgentStatus(state as keyof typeof grokKind))])
    }
  })
})

describe('the ring\'s answer without a status view costs nothing per update', () => {
  it('guard: no clock read, the same answer as the fold, worked out once per rollup', () => {
    const now = vi.spyOn(Date, 'now')
    try {
      for (const c of CASES) {
        const rollup = { ...c.rollup } as AgentRollupInput
        const first = rollupShowsNeedsYouRing(rollup)
        expect([c.name, first]).toEqual([c.name, showsNeedsYouRing(agentStatus({ rollup, unseen: null, heartbeatEnabled: false, now: 1 }))])
        expect(rollupShowsNeedsYouRing(rollup)).toBe(first)
      }
      expect(rollupShowsNeedsYouRing(null)).toBe(false)
      expect(now).not.toHaveBeenCalled()
    } finally {
      now.mockRestore()
    }
    const src = read('src/renderer/components/AgentStatus/useNeedsYouRing.ts')
    expect(src).toContain('new WeakMap<AgentRollupInput, boolean>()')
    expect(src).toContain('now: 0')
  })

  it('guard: the fold\'s answer does not depend on the clock', () => {
    for (const c of CASES) {
      const a = agentStatus({ rollup: c.rollup as AgentRollupInput, unseen: null, heartbeatEnabled: false, now: 0 })
      const b = agentStatus({ rollup: c.rollup as AgentRollupInput, unseen: null, heartbeatEnabled: false })
      expect([c.name, a]).toEqual([c.name, b])
    }
  })
})

describe('one helper decides the ring', () => {
  it('guard: showsNeedsYouRing is the triangle\'s own status, and outranks "not viewed"', () => {
    for (const c of CASES) {
      for (const unseen of [null, 'done', 'failed'] as const) {
        const view = agentStatus({ rollup: c.rollup as AgentRollupInput, unseen, heartbeatEnabled: false })
        expect([c.name, unseen, showsNeedsYouRing(view)]).toEqual([c.name, unseen, view.status === 'needs-you'])
        expect([c.name, unseen, showsNeedsYouRing(view)]).toEqual([c.name, unseen, c.needsYou])
      }
    }
  })

  it('guard: every row sets the ring through it, never from a copy of the rule', () => {
    const files = [
      'src/renderer/components/Sidebar/Sidebar.tsx',
      'src/renderer/components/Home/HomeSidebar.tsx',
      'src/renderer/components/GrokBots/GrokBotRows.tsx',
      'src/renderer/components/AgentStatus/useNeedsYouRing.ts',
      'src/renderer/lib/home-agent-status.ts',
    ]
    for (const f of files) {
      const src = read(f)
      const sets = Array.from(src.matchAll(/needsYou=\{([^}]*\)?)\}/g), (m) => m[1])
      for (const s of sets) expect([f, s.startsWith('showsNeedsYouRing(')]).toEqual([f, true])
      expect([f, src.includes('showsNeedsYouRing(')]).toEqual([f, true])
    }
    // Nothing else spells out the rule for the ring.
    for (const f of files) {
      expect([f, /data-needs-you=\{[^}]*status\s*===/.test(read(f))]).toEqual([f, false])
    }
  })
})

describe('the ring\'s styles', () => {
  const css = strip(read('src/renderer/globals.css'))
  const rules = Array.from(css.matchAll(/([^{}]+)\{([^{}]*)\}/g), (m) => ({ selector: m[1].trim(), body: m[2] }))
  const ring = rules.filter((r) => /data-needs-you/.test(r.selector))
  const row = ring.filter((r) => r.selector.includes('[data-agent-row-avatar]') && r.selector.endsWith('::after'))

  it('guard: the rules key on the attribute, with no :has(), and stop at a Garden', () => {
    expect(ring.length).toBeGreaterThanOrEqual(3)
    for (const r of ring) {
      expect([r.selector, r.selector.includes(':has(')]).toEqual([r.selector, false])
      expect([r.selector, r.selector.includes(':not([data-zen-root] *)')]).toEqual([r.selector, true])
    }
    // Nothing anywhere finds the status by looking inside the row.
    expect(css).not.toMatch(/:has\([^)]*data-agent-status/)
    expect(css).not.toContain('data-ny-variant')
  })

  it('guard: nothing moves: no animation, transition or will-change on the ring', () => {
    for (const r of ring) expect([r.selector, /animation|transition|will-change/.test(r.body)]).toEqual([r.selector, false])
  })

  it('guard: Glass is a 1.5px round ring 3px out, in the needs-you edge colour', () => {
    const glassRow = row.find((r) => !r.selector.includes('terminal'))!
    expect(glassRow.body).toMatch(/inset:\s*-3px/)
    expect(glassRow.body).toMatch(/border:\s*1\.5px solid var\(--ny-edge\)/)
    expect(glassRow.body).toMatch(/border-radius:\s*9999px/)
    expect(css).toMatch(/--ny-edge:\s*var\(--color-status-needs-you\)/)
  })

  it('guard: Terminal keeps the cut square: the avatar\'s cut grown by 3px, a 1.5px frame', () => {
    const exact = (c: number): number => c + 3 * (2 - Math.SQRT2)
    const cut = (c: number): number => Math.round(exact(c) * 1000) / 1000
    const inner = (c: number): number => Math.round((exact(c) + 1.5 * (Math.SQRT2 - 1)) * 1000) / 1000
    for (const [rules, avatarCut] of [[row, 5]] as const) {
      const t = rules.find((r) => r.selector.startsWith('html[data-style="terminal"]'))!
      expect(t, 'a Terminal rule').toBeTruthy()
      expect(t.body).toMatch(/border-radius:\s*0/)
      expect(t.body).toMatch(/background:\s*var\(--ny-edge\)/)
      expect(t.body).toContain('clip-path: polygon(evenodd,')
      expect(t.body).toContain(`--ny-cut: ${cut(avatarCut)}px`)
      expect(t.body).toContain('var(--ny-cut) 0')
      expect(inner(avatarCut) - cut(avatarCut)).toBeCloseTo(0.622, 2)
      expect(t.body).toContain('calc(var(--ny-cut) + 0.622px) 1.5px')
    }
    // Active's 18px pictures have a 4px cut.
    const small = ring.find((r) => r.selector.endsWith('[data-active-avatar]::after') && !r.selector.includes('agent-row-avatar'))
    expect(small?.body).toContain(`--ny-cut: ${cut(4)}px`)
  })

  it('guard: with Squircle picked, the ring takes the avatar\'s shape', () => {
    const sq = strip(read('src/renderer/corners-squircle.css'))
    const r = Array.from(sq.matchAll(/([^{}]+)\{([^{}]*)\}/g), (m) => ({ selector: m[1], body: m[2] })).find((x) =>
      x.selector.includes('[data-needs-you]'),
    )
    expect(r?.selector).toContain('[data-needs-you] > [data-agent-row-avatar], [data-needs-you] > [data-active-avatar]')
    expect(r?.selector.trim().endsWith('::after')).toBe(true)
    expect(r?.body).toMatch(/corner-shape:\s*var\(--corner-shape-avatar\)/)
  })
})
