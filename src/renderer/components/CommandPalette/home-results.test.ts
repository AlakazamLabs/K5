// The palette's Home agents: what it lists and in what order. Pure, over
// plain values (the stores feed it in the palette).

import { describe, it, expect, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

import { buildHomeResults, fuzzyMatch } from './home-results'
import { matchRanges } from './palette-row-parts'
import type { Home, HomeRow } from '@/stores/homes'
import type { ConnectHost } from '@/stores/connect-host'

const hosts = [
  { id: 'b', label: 'B box', hostname: 'b.example.k2.dev', port: 443, secure: true, token: 'tok' },
  { id: 'c', label: 'C box', hostname: 'c.example.k2.dev', port: 443, secure: true, token: 'tok' },
] as ConnectHost[]

const ws = (id: string, handle: string) => ({ id, name: handle, path: `/ws/${handle}`, handle, color: '#888888', iconUrl: null })
const projects = [ws('pa', 'alpha'), ws('pb', 'bee'), ws('pc', 'cee')]

const row = (address: string, label: string, extra: Partial<HomeRow> = {}): HomeRow => ({ address, workspaceId: null, label, ...extra })

const build = (homes: Home[], selectedId: string, query = '') =>
  buildHomeResults({ homes, selectedId, projects, connectedKey: 'local', hosts, query })

const keys = (r: ReturnType<typeof build>) => r.results.map((x) => `${x.homeName}:${x.address}`)

describe('the palette’s Home agents', () => {
  it('guard: the selected group comes first, then the other groups in order, each in the order Home shows', () => {
    const homes: Home[] = [
      { id: 'g1', name: 'One', rows: [row('alpha::local', 'Alpha')] },
      { id: 'g2', name: 'Two', rows: [row('bee::local', 'Bee'), row('zed::b.example.k2.dev', 'Zed', { pinOrder: 'a0' })] },
    ]
    expect(keys(build(homes, 'g2'))).toEqual(['Two:zed::b.example.k2.dev', 'Two:bee::local', 'One:alpha::local'])
  })

  it('guard: a row in several groups is listed once, under the selected group, else the first that has it', () => {
    const homes: Home[] = [
      { id: 'g1', name: 'One', rows: [row('alpha::local', 'Alpha')] },
      { id: 'g2', name: 'Two', rows: [row('bee::local', 'Bee'), row('alpha::local', 'Alpha')] },
      { id: 'g3', name: 'Three', rows: [row('bee::local', 'Bee')] },
    ]
    expect(keys(build(homes, 'g2'))).toEqual(['Two:bee::local', 'Two:alpha::local'])
    expect(keys(build(homes, 'g3'))).toEqual(['Three:bee::local', 'One:alpha::local'])
  })

  it('guard: this server’s agents on Home are named for the server list to leave out, matching or not', () => {
    const homes: Home[] = [{ id: 'g1', name: 'One', rows: [row('alpha::local', 'Alpha'), row('bee::local', 'Bee')] }]
    const r = build(homes, 'g1', 'alpha')
    expect(r.results.map((x) => x.projectId)).toEqual(['pa'])
    expect([...r.homeProjectIds].sort()).toEqual(['pa', 'pb'])
  })

  it('guard: a row on another server carries that server’s name; this server’s rows carry none', () => {
    const homes: Home[] = [
      { id: 'g1', name: 'One', rows: [row('alpha::local', 'Alpha'), row('alpha::b.example.k2.dev', 'alpha'), row('alpha::c.example.k2.dev', 'alpha')] },
    ]
    const r = build(homes, 'g1')
    expect(r.results.map((x) => [x.name, x.place, x.projectId])).toEqual([
      ['alpha', null, 'pa'],
      ['alpha', 'B box', null],
      ['alpha', 'C box', null],
    ])
  })

  it('guard: people and channels are not listed', () => {
    const homes: Home[] = [
      {
        id: 'g1',
        name: 'One',
        rows: [row('alice::local', 'Alice', { kind: 'person' }), row('bee::local', 'Bee')],
      },
    ]
    expect(keys(build(homes, 'g1'))).toEqual(['One:bee::local'])
  })

  it('guard: matches the name, plus the server name for another server’s row, plus the folder on this one', () => {
    const homes: Home[] = [
      { id: 'g1', name: 'One', rows: [row('alpha::local', 'Alpha'), row('alpha::b.example.k2.dev', 'alpha'), row('zed::c.example.k2.dev', 'Zed')] },
    ]
    expect(keys(build(homes, 'g1', 'alpha'))).toEqual(['One:alpha::local', 'One:alpha::b.example.k2.dev'])
    expect(keys(build(homes, 'g1', 'alpha b box'))).toEqual(['One:alpha::b.example.k2.dev'])
    expect(keys(build(homes, 'g1', 'c box'))).toEqual(['One:zed::c.example.k2.dev'])
    expect(keys(build(homes, 'g1', '/ws/alpha'))).toEqual(['One:alpha::local'])
    expect(keys(build(homes, 'g1', 'nothing here'))).toEqual([])
  })

  it('guard: the fuzzy match takes every word anywhere, or the letters in order', () => {
    expect(fuzzyMatch('k2so-website', 'k2 web')).toBe(true)
    expect(fuzzyMatch('k2so-website', 'kweb')).toBe(true)
    expect(fuzzyMatch('k2so-website', 'bew')).toBe(false)
    expect(fuzzyMatch('anything', '')).toBe(true)
  })
})

describe('the words a row is marked for', () => {
  it('guard: each typed word where it appears as typed, any case, overlaps merged', () => {
    expect(matchRanges('Storefront', 'store')).toEqual([[0, 5]])
    expect(matchRanges('Recipe book', 'BOOK rec')).toEqual([[0, 3], [7, 11]])
    expect(matchRanges('banana', 'an na')).toEqual([[1, 6]])
  })
  it('guard: letters that only appear scattered mark nothing', () => {
    expect(matchRanges('k2so-website', 'kweb')).toEqual([])
    expect(matchRanges('anything', '')).toEqual([])
  })
})
