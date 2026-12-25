// Desktop mode's collapsed rail is as wide as the window buttons above it,
// fail loud:
//   - on macOS the rail ends the buttons' own gap after the green one, in
//     both Styles (Glass's buttons sit nudged in from the tile's corner);
//   - the tiles' rail takes the same width where the buttons are not in it
//     (the Windows strip, the web), so it is one width everywhere;
//   - the tiles still fit: the picture shrinks with the rail and each tile
//     keeps a 44px target.

import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'
import { TRAFFIC_LIGHT_CLUSTER_RIGHT_PX } from '@/lib/desktop-chrome'
import { desktopLightsNudge } from '@/lib/desktop-mode/desktop-lights'
import { TILE_RAIL_EXTRA_PX, railPicture } from '@/lib/desktop-mode/sidebar-tiles'

const HERE = dirname(fileURLToPath(import.meta.url))
const read = (rel: string): string => readFileSync(join(HERE, rel), 'utf8')
const noComments = (s: string): string => s.replace(/\/\*[\s\S]*?\*\//g, ' ')

const lightsCss = noComments(read('desktop-lights.css'))
const rules = Array.from(lightsCss.matchAll(/([^{}]+)\{([^}]*)\}/g), (m) => ({ sel: m[1].trim(), body: m[2] }))
const decls = (sel: string): Record<string, string> => {
  const body = rules.find((r) => r.sel === sel)?.body
  if (body === undefined) throw new Error(`no rule ${sel}`)
  return Object.fromEntries(Array.from(body.matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g), (m) => [m[1], m[2].trim()]))
}

/** Resolves var() against `vars` (each var's own fallback when unset). */
function resolve(expr: string, vars: Record<string, string>, depth = 0): string {
  if (depth > 100) throw new Error(`var() loop in ${expr}`)
  const at = expr.indexOf('var(')
  if (at < 0) return expr
  // The var()'s own closing paren, and its first top-level comma.
  let level = 0
  let comma = -1
  let end = -1
  for (let i = at + 3; i < expr.length; i++) {
    const c = expr[i]
    if (c === '(') level++
    else if (c === ')' && --level === 0) {
      end = i
      break
    } else if (c === ',' && level === 1 && comma < 0) comma = i
  }
  if (end < 0) throw new Error(`unclosed var() in ${expr}`)
  const name = expr.slice(at + 4, comma < 0 ? end : comma).trim()
  const fallback = comma < 0 ? undefined : expr.slice(comma + 1, end).trim()
  const value = vars[name] ?? fallback
  if (value === undefined) throw new Error(`${name} is unset and has no fallback`)
  const inner = resolve(value, vars, depth + 1)
  return resolve(`${expr.slice(0, at)}(${inner})${expr.slice(end + 1)}`, vars, depth + 1)
}

/** Evaluates px sums, calc() and max(), as the stylesheet writes them. */
function px(expr: string): number {
  const src = expr.replace(/calc/g, '').replace(/(\d+(?:\.\d+)?)px/g, '$1')
  const toks = src.match(/max|\d+(?:\.\d+)?|[-+(),]/g) ?? []
  let i = 0
  const sum = (): number => {
    let v = term()
    while (toks[i] === '+' || toks[i] === '-') v = toks[i++] === '+' ? v + term() : v - term()
    return v
  }
  const term = (): number => {
    const t = toks[i++]
    if (t === '(') {
      const v = sum()
      expect(toks[i++]).toBe(')')
      return v
    }
    if (t === 'max') {
      expect(toks[i++]).toBe('(')
      const args = [sum()]
      while (toks[i] === ',') {
        i++
        args.push(sum())
      }
      expect(toks[i++]).toBe(')')
      return Math.max(...args)
    }
    const n = Number(t)
    if (!Number.isFinite(n)) throw new Error(`bad token ${t} in ${expr}`)
    return n
  }
  const v = sum()
  expect(i, expr).toBe(toks.length)
  return v
}

const shell = decls('[data-desktop-shell]')
const glassShell = decls('html[data-style="glass"] [data-desktop-shell]')
const macShell = decls('[data-desktop-shell][data-lights="sidebar"]')
const looks = { terminal: shell, glass: { ...shell, ...glassShell } } as const
const tilesRail = /export const TILE_RAIL_BASE = '([^']+)'/.exec(read('SidebarTile.tsx'))?.[1] ?? ''

describe('the collapsed rail: as wide as the window buttons', () => {
  it('guard: on macOS the rail is 78px in Terminal and 84px in Glass at 100%', () => {
    expect(px(resolve('var(--k2-rail-w)', { ...looks.terminal, ...macShell }))).toBe(78)
    expect(px(resolve('var(--k2-rail-w)', { ...looks.glass, ...macShell }))).toBe(84)
  })

  it("guard: it ends the buttons' own gap after the green one, the gap between two buttons", () => {
    // macOS 27's buttons: 14px wide, origins 9 / 32 / 55, so 9px apart.
    expect(px(resolve('var(--dm-lights-gap)', shell))).toBe(32 - 9 - 14)
    for (const [style, vars] of Object.entries(looks)) {
      const end = px(resolve('var(--dm-lights-end)', vars))
      expect(end, style).toBe(TRAFFIC_LIGHT_CLUSTER_RIGHT_PX + desktopLightsNudge(style).x)
      expect(px(resolve('var(--k2-rail-w)', { ...vars, ...macShell })) - end, style).toBe(9)
    }
  })

  it('guard: the tiles\' rail is the same width with no buttons in it (Windows, the web)', () => {
    expect(tilesRail).toMatch(/^var\(--k2-rail-w, /)
    for (const [style, vars] of Object.entries(looks)) {
      expect(px(resolve(tilesRail, vars)), style).toBe(px(resolve('var(--k2-rail-w)', { ...vars, ...macShell })))
    }
    // Nothing set at all (no shell): still the Terminal width, never under 48px.
    expect(px(resolve(tilesRail, {}))).toBe(78)
  })

  it('guard: the tiles\' rail is TILE_RAIL_EXTRA_PX (8px) wider than the buttons need (86px Terminal, 92px Glass on macOS), its pictures with it', () => {
    expect(TILE_RAIL_EXTRA_PX).toBe(8)
    expect(read('SidebarTile.tsx')).toContain('export const TILE_RAIL_WIDTH = `calc(${TILE_RAIL_BASE} + ${TILE_RAIL_EXTRA_PX}px)`')
    const terminal = px(resolve(tilesRail, { ...looks.terminal, ...macShell })) + TILE_RAIL_EXTRA_PX
    const glass = px(resolve(tilesRail, { ...looks.glass, ...macShell })) + TILE_RAIL_EXTRA_PX
    expect([terminal, glass]).toEqual([86, 92])
    expect(railPicture(terminal - 1)).toBe(55)
    expect(railPicture(glass - 2)).toBe(58)
  })

  it('guard: the pictures shrink with it (49px, 52px: equal room each side, the unread dot in it) and each tile keeps a 44px target', () => {
    const terminal = px(resolve('var(--k2-rail-w)', { ...looks.terminal, ...macShell }))
    const glass = px(resolve('var(--k2-rail-w)', { ...looks.glass, ...macShell }))
    // Inside the edge lines: Terminal's rail draws one at its right, Glass's
    // tile edge runs round it.
    const inner = { terminal: terminal - 1, glass: glass - 2 }
    expect(railPicture(inner.terminal)).toBe(49)
    expect(railPicture(inner.glass)).toBe(52)
    for (const w of [inner.terminal, inner.glass]) {
      // The tile is the column (the rail less 4px a side); its picture with
      // the plate's 6px above and below.
      expect(w - 8).toBeGreaterThanOrEqual(44)
      expect(railPicture(w) + 2 * 6).toBeGreaterThanOrEqual(44)
    }
  })
})
