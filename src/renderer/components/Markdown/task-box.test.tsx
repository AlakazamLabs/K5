// @vitest-environment jsdom
// A markdown task box (`- [x]`) is the shared checkbox, not the browser's own
// box in the system accent colour. Checked, it fills like the accent Button,
// under the on-accent tick; read-only, it stays at full strength. Palette
// colours are read from the style packages and measured with the WCAG formula.
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { MarkdownInGardenContext } from './garden-scope'
import remarkGfm from 'remark-gfm'
import Markdown from './Markdown'
import { ChatMessageBody } from '@/components/common/ChatMessage'
import { getStyle } from '@/styles.generated'
import { accentVarsFor, deriveAccentVars } from '@/lib/style-accent'

vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({ writeText: vi.fn(async () => undefined) }))

const repo = join(__dirname, '..', '..', '..', '..')
const strip = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, ' ')
const globals = strip(readFileSync(join(repo, 'src/renderer/globals.css'), 'utf8'))
const generated = strip(readFileSync(join(repo, 'src/renderer/styles.generated.css'), 'utf8'))

/** The body of the rule whose selector is exactly `sel`, at a line start. */
function rule(css: string, sel: string): string {
  const at = css.indexOf(`\n${sel} {`)
  expect(at, `no rule for ${sel}`).toBeGreaterThanOrEqual(0)
  return css.slice(at + 1, css.indexOf('}', at) + 1)
}

afterEach(cleanup)

const SAMPLE = '- [x] sample done\n- [ ] sample to do\n- [x] sample also done'

function boxes(container: HTMLElement): HTMLInputElement[] {
  return [...container.querySelectorAll<HTMLInputElement>('input[type="checkbox"]')]
}

describe('markdown task boxes', () => {
  it('guard: the Markdown wrapper draws every task box as the shared, read-only checkbox', () => {
    const { container } = render(<Markdown remarkPlugins={[remarkGfm]}>{SAMPLE}</Markdown>)
    const list = boxes(container)
    expect(list.map((b) => b.checked)).toEqual([true, false, true])
    for (const b of list) {
      expect(b.classList.contains('k2-checkbox')).toBe(true)
      expect(b.getAttribute('data-k2-chamfer')).toBe('chip')
      expect(b.hasAttribute('data-k2-task')).toBe(true)
      expect(b.disabled).toBe(true)
      expect(b.getAttribute('style') ?? '').not.toMatch(/accent-color/)
    }
  })

  it('guard: a chat message (the Thread, Project chat) gets the same boxes alongside its own rehype steps', () => {
    const { container } = render(<ChatMessageBody text={SAMPLE} />)
    const list = boxes(container)
    expect(list).toHaveLength(3)
    expect(list.every((b) => b.classList.contains('k2-checkbox') && b.hasAttribute('data-k2-task') && b.disabled)).toBe(true)
  })

  it('guard: every markdown surface renders through the wrapper, which stamps the boxes', () => {
    const src = readFileSync(join(__dirname, 'Markdown.tsx'), 'utf8')
    expect(src).toContain('const rehypePlugins = [...(props.rehypePlugins ?? []), ...(inGarden ? [] : [markTaskBoxes, sizeOrderedLists]),')
    expect(readFileSync(join(repo, 'src/renderer/components/FileViewerPane/MarkdownPreview.tsx'), 'utf8')).toContain("import Markdown from '@/components/Markdown/Markdown'")
    expect(readFileSync(join(repo, 'src/renderer/components/common/ChatMessage.tsx'), 'utf8')).toContain("import Markdown from '@/components/Markdown/Markdown'")
  })

  it('guard: in a Garden a task list is left as it was: the browser\'s own box, unstamped', () => {
    for (const body of [
      <Markdown remarkPlugins={[remarkGfm]}>{SAMPLE}</Markdown>,
      <ChatMessageBody text={SAMPLE} />,
    ]) {
      const { container, unmount } = render(
        <MarkdownInGardenContext.Provider value={true}>
          <div data-zen-root="">{body}</div>
        </MarkdownInGardenContext.Provider>,
      )
      const list = boxes(container)
      expect(list.map((b) => b.checked)).toEqual([true, false, true])
      for (const b of list) {
        expect(b.className).toBe('')
        expect(b.hasAttribute('data-k2-task')).toBe(false)
        expect(b.hasAttribute('data-k2-chamfer')).toBe(false)
        expect(b.disabled).toBe(true)
      }
      unmount()
    }
    // ZenRoot (the only [data-zen-root]) says so to everything under it.
    const zen = readFileSync(join(repo, 'src/renderer/components/Zen/ZenRoot.tsx'), 'utf8')
    expect(zen).toMatch(/data-zen-root=""[\s\S]*<MarkdownInGardenContext\.Provider value=\{true\}>[\s\S]*<ZenPage /)
    // The Garden keeps today's rule, and no task-box rule reaches into it.
    expect(rule(globals, '.markdown-content input[type="checkbox"]:where([data-zen-root] *)')).toMatch(/margin-right: 6px;\s*accent-color: var\(--color-accent\);/)
    const task = [...globals.matchAll(/([^{}]*)\{/g)].map((m) => m[1].trim()).filter((sel) => sel.includes('[data-k2-task]'))
    expect(task.length).toBeGreaterThanOrEqual(5)
    for (const sel of task) expect(sel, sel).toMatch(/:where\(:not\(\[data-zen-root\] \*\)\)$/)
  })

  it('guard: the shared box draws its own look (appearance none), and nothing leans on accent-color', () => {
    const base = rule(globals, '.k2-radio,\n.k2-checkbox')
    expect(base).toContain('appearance: none')
    // accent-color is left only on the Garden's own box, which keeps the browser's.
    const uses = [...globals.matchAll(/([^{}]*)\{[^{}]*(?:^|[\s;{])accent-color\s*:[^{}]*\}/g)].map((m) => m[1].trim())
    expect(uses).toEqual(['.markdown-content input[type="checkbox"]:where([data-zen-root] *)'])
  })

  it('guard: checked fills with the accent Button\'s fill and edge, under the shared on-accent tick', () => {
    const button = readFileSync(join(repo, 'src/renderer/components/ui/Button.tsx'), 'utf8')
    expect(button).toContain("'bg-[var(--color-accent-fill)] border border-[var(--color-accent-edge,var(--color-accent-fill))] text-[var(--color-on-accent)]")
    const checked = rule(globals, '.k2-checkbox[data-k2-task]:checked:where(:not([data-zen-root] *))')
    expect(checked).toContain('background-color: var(--color-accent-fill)')
    expect(checked).toContain('border-color: var(--color-accent-edge, var(--color-accent-fill))')
    // One tick: the shared checkbox's, in the on-accent ink.
    expect(checked).not.toMatch(/background-image|background:/)
    const tick = rule(globals, '.k2-checkbox:checked')
    expect(tick.match(/var\(--color-on-accent\)/g)).toHaveLength(4)
  })

  it('guard: read-only reads clearly: full strength, no hover, no pointer', () => {
    expect(rule(globals, '.k2-checkbox[data-k2-task]:disabled:where(:not([data-zen-root] *))')).toContain('opacity: 1')
    // The shared hover and pointer skip a disabled box.
    expect(globals).toContain('.k2-checkbox:hover:not(:disabled):not(:checked):not(:indeterminate) {')
    expect(rule(globals, '.k2-radio:disabled,\n.k2-checkbox:disabled')).toContain('cursor: default')
  })

  it('guard: in a bubble the edge is the bubble\'s text, and on your own bubble the box turns over', () => {
    expect(rule(globals, '[data-zen-bubble] .k2-checkbox[data-k2-task]:where(:not([data-zen-root] *))')).toContain('--color-control-edge: var(--color-text-muted)')
    const mine = rule(globals, '[data-zen-bubble="me"] .k2-checkbox[data-k2-task]:where(:not([data-zen-root] *))')
    expect(mine).toContain('--color-control-edge: var(--zen-bubble-me-text)')
    expect(mine).toContain('--color-accent-fill: var(--zen-bubble-me-text)')
    expect(mine).toContain('--color-on-accent: var(--zen-bubble-me)')
  })
})

// ── Contrast ────────────────────────────────────────────────────────────

type Rgb = [number, number, number]

function hex(value: string): Rgb {
  const m = /^#([0-9a-f]{6})$/i.exec(value.trim())
  if (!m) throw new Error(`not a #rrggbb colour: ${value}`)
  return [0, 2, 4].map((i) => parseInt(m[1].slice(i, i + 2), 16)) as Rgb
}

function luminance([r, g, b]: Rgb): number {
  const lin = (v: number): number => {
    const s = v / 255
    return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4
  }
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

function contrast(a: Rgb, b: Rgb): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x)
  return (hi + 0.05) / (lo + 0.05)
}

/** Every palette of the two styles, and its scheme. */
const PALETTES = (['terminal', 'glass'] as const).flatMap((style) =>
  getStyle(style)!.palettes.map((p) => [style, p.id, p.schemes.includes('light') && !p.schemes.includes('dark') ? 'light' : 'dark'] as const),
)

function palette(style: string, id: string): Record<string, string> {
  const json = JSON.parse(readFileSync(join(repo, 'styles', style, 'palettes', `${id}.json`), 'utf8'))
  return Object.fromEntries(Object.entries(json.color as Record<string, { $value: string }>).map(([k, v]) => [k, v.$value]))
}

/** A slot the palette leaves out takes the one every style gets (`:root`). */
function rootSlot(slot: string): string {
  const root = /(?:^|\n):root \{([^}]*)\}/.exec(generated)![1]
  const m = new RegExp(`--color-${slot}:\\s*([^;]+);`).exec(root)
  if (!m) throw new Error(`no --color-${slot} on :root`)
  return m[1].trim()
}

/** The colour a slot paints, for the forms the shipped palettes use. */
function resolve(style: string, id: string, value: string): Rgb {
  const v = value.trim()
  if (v.startsWith('#')) return hex(v)
  if (v === 'black') return [0, 0, 0]
  if (v === 'white') return [255, 255, 255]
  if (v === 'var(--glass-accent)') {
    const overrides = readFileSync(join(repo, 'styles', style, 'overrides.css'), 'utf8')
    return hex(/--glass-accent:\s*(#[0-9a-f]{6})/i.exec(overrides)![1])
  }
  const ref = /^var\(--color-([a-z-]+)\)$/.exec(v)
  if (ref) return resolve(style, id, palette(style, id)[ref[1]] ?? rootSlot(ref[1]))
  const m = /^color-mix\(in srgb, (.+) (\d+)%, (black|white)\)$/.exec(v)
  if (!m) throw new Error(`can't resolve ${value}`)
  const [a, b, t] = [resolve(style, id, m[1]), resolve(style, id, m[3]), Number(m[2]) / 100]
  return a.map((c, i) => c * t + b[i] * (1 - t)) as Rgb
}

/** The checked box's fill and tick, and the page grounds, for a palette and
 *  an accent choice (null: the palette's own). */
function look(style: string, id: string, scheme: 'light' | 'dark', choice: string | null): { fill: Rgb; tick: Rgb } {
  if (choice === null) {
    return { fill: resolve(style, id, 'var(--color-accent-fill)'), tick: resolve(style, id, 'var(--color-on-accent)') }
  }
  const meta = getStyle(style)!.palettes.find((p) => p.id === id)!
  const vars = choice.startsWith('#') ? deriveAccentVars(choice, meta, scheme) : accentVarsFor(choice, meta, scheme)
  return { fill: hex(vars['--color-accent-fill']), tick: hex(vars['--color-on-accent']) }
}

/** Custom accents across the wheel and the extremes. */
const CUSTOM = ['#ff3b30', '#ff9500', '#ffcc00', '#34c759', '#00c7be', '#5856d6', '#af52de', '#ff2d55', '#8e8e93', '#ffffff', '#000000']

describe('markdown task box contrast', () => {
  it('covers the four shipped looks and the Yellow palettes', () => {
    const ids = PALETTES.map(([s, id]) => `${s}/${id}`)
    for (const want of ['terminal/charcoal', 'terminal/paper', 'terminal/yellow', 'glass/obsidian', 'glass/veil', 'glass/yellow']) {
      expect(ids).toContain(want)
    }
  })

  it.each(PALETTES)('guard: the unchecked edge holds 3:1 on the page, a card and a raised card (%s %s)', (style, id) => {
    const p = palette(style, id)
    for (const ground of ['bg', 'bg-surface', 'bg-elevated']) {
      expect(contrast(resolve(style, id, p['control-edge']), resolve(style, id, p[ground])), `${style}/${id} edge on ${ground}`).toBeGreaterThanOrEqual(3)
    }
  })

  it.each(PALETTES)('guard: the tick holds 3:1 on the checked fill, with the palette\'s accent, Yellow and custom accents (%s %s)', (style, id, scheme) => {
    for (const choice of [null, 'yellow', ...CUSTOM]) {
      const { fill, tick } = look(style, id, scheme, choice)
      expect(contrast(tick, fill), `${style}/${id} ${choice ?? 'own accent'}`).toBeGreaterThanOrEqual(3)
    }
  })

  it.each(PALETTES)('guard: in the agent\'s bubble the edge (its text at 72%%) holds 3:1 on the bubble (%s %s)', (style, id) => {
    const p = palette(style, id)
    const bubble = resolve(style, id, p['bubble-agent'] ?? p['bg-elevated'])
    const text = resolve(style, id, p['text-primary'])
    const edge = text.map((c, i) => c * 0.72 + bubble[i] * 0.28) as Rgb
    expect(contrast(edge, bubble)).toBeGreaterThanOrEqual(3)
  })

  it.each(PALETTES)('guard: on your own bubble (the fill) the turned-over box holds 3:1 (%s %s)', (style, id, scheme) => {
    for (const choice of [null, 'yellow']) {
      // Edge and fill are the bubble's words, the tick is the bubble.
      const { fill: bubble, tick: words } = look(style, id, scheme, choice)
      expect(contrast(words, bubble), `${style}/${id} ${choice ?? 'own accent'}`).toBeGreaterThanOrEqual(3)
    }
  })
})
