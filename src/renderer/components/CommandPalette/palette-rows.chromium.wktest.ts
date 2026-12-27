// The Cmd+K palette in full Chromium: the live CommandPalette and its stores,
// the app's stylesheet, in all four looks (Glass dark in its default
// palette). Two things jsdom can't show:
//
//   - the server's name on another server's row reads at 4.5:1 or more
//     against what is painted behind it, on a normal row and on the picked
//     row (the ground is read back from the pixels, the ink from the
//     computed colour);
//   - with the pointer resting still over the list, the arrow keys walk the
//     pick one row at a time to the last row and back to the first, whose
//     heading shows, though the list scrolls under the pointer.
//
//   bun run test:chromium   (npx playwright install chromium first)
//
// CHROMIUM_PATH runs it in another build of Chrome.

import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, resolve } from 'node:path'
import { build, type Plugin } from 'esbuild'
import { chromium, type Browser, type Page } from 'playwright'
import { PNG } from 'pngjs'
import { compile } from 'tailwindcss'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'

const require = createRequire(import.meta.url)
const here = resolve(__dirname)
const renderer = resolve(__dirname, '../..')

/** The desktop shell's bridge is not here: every call answers nothing. */
const TAURI = `
  const nothing = () => Promise.resolve(() => {})
  const win = () => ({ label: 'main', listen: nothing, onFocusChanged: nothing, isFocused: () => Promise.resolve(true) })
  class Nothing {}
  module.exports = {
    invoke: nothing, listen: nothing, emit: nothing, emitTo: nothing, openUrl: nothing, readText: nothing,
    writeText: nothing, revealItemInDir: nothing, getAllWindows: () => Promise.resolve([]),
    getCurrentWindow: win, getCurrentWebviewWindow: win, Channel: Nothing, Window: Nothing,
  }
`

const appPaths: Plugin = {
  name: 'palette-page',
  setup(b) {
    b.onResolve({ filter: /^@tauri-apps\// }, (args) => ({ path: args.path, namespace: 'tauri' }))
    b.onLoad({ filter: /.*/, namespace: 'tauri' }, () => ({ contents: TAURI, loader: 'js' }))
    // `@/…` resolves to src/renderer, as in the app's Vite config.
    b.onResolve({ filter: /^@\// }, (args) => b.resolve(`./${args.path.slice(2)}`, { resolveDir: renderer, kind: args.kind }))
    b.onResolve({ filter: /^@shared\// }, (args) =>
      b.resolve(`./${args.path.slice(8)}`, { resolveDir: resolve(renderer, '../shared'), kind: args.kind }),
    )
  },
}

async function bundle(): Promise<{ js: string; sources: string[] }> {
  const entry = `
    import { createElement as h } from 'react'
    import { createRoot } from 'react-dom/client'
    import CommandPalette from './CommandPalette'
    import { useCommandPaletteStore } from '@/stores/command-palette'
    import { useProjectsStore } from '@/stores/projects'
    import { useHomesStore } from '@/stores/homes'
    import { useConnectHostStore } from '@/stores/connect-host'
    import { usePageViewStore } from '@/stores/page-view'
    window.palette = {
      mount(seed) {
        useConnectHostStore.setState({ hosts: seed.hosts, activeHost: 'local', connectionStatus: 'connected' })
        useProjectsStore.setState({ projects: seed.projects, activeProjectId: null, activeWorkspaceId: null })
        useHomesStore.setState({ homes: seed.homes, selectedId: seed.homes[0].id })
        usePageViewStore.setState({ page: 'feedback' })
        createRoot(document.getElementById('root')).render(h(CommandPalette))
        useCommandPaletteStore.getState().open()
      },
    }
  `
  const out = await build({
    stdin: { contents: entry, resolveDir: here, loader: 'ts' },
    bundle: true,
    write: false,
    metafile: true,
    format: 'iife',
    target: 'es2022',
    jsx: 'automatic',
    loader: { '.css': 'empty', '.svg': 'dataurl', '.png': 'dataurl' },
    define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env': JSON.stringify({ DEV: false, PROD: true, MODE: 'production' }) },
    plugins: [appPaths],
    logLevel: 'silent',
  })
  const sources = Object.keys(out.metafile.inputs).filter((p) => /\.(tsx?|jsx?)$/.test(p) && !p.includes('node_modules'))
  return { js: out.outputFiles[0].text, sources }
}

/** The app's stylesheet with the classes the bundled renderer files use
 *  (every word in them, as Tailwind's own scan reads a file). */
async function appCss(sources: string[]): Promise<string> {
  const compiler = await compile(readFileSync(resolve(renderer, 'globals.css'), 'utf8'), {
    base: renderer,
    loadStylesheet: async (id: string, base: string) => {
      const path = id === 'tailwindcss' ? require.resolve('tailwindcss/index.css') : resolve(base, id)
      return { path, base: dirname(path), content: readFileSync(path, 'utf8') }
    },
  })
  const words = new Set<string>()
  for (const s of sources) {
    const text = readFileSync(resolve(process.cwd(), s), 'utf8')
    for (const w of text.split(/[\s'"`{}]+/)) if (w) words.add(w)
  }
  return compiler.build([...words]).replace(/@font-face\s*\{[^}]*\}/g, '')
}

const LOOKS = [
  { key: 'glass light', style: 'glass', palette: 'veil', scheme: 'light' },
  { key: 'glass dark', style: 'glass', palette: 'yellow', scheme: 'dark' },
  { key: 'terminal light', style: 'terminal', palette: 'paper', scheme: 'light' },
  { key: 'terminal dark', style: 'terminal', palette: 'charcoal', scheme: 'dark' },
] as const

const SERVER = 'North Office'
const HOST = { id: 'n', label: SERVER, hostname: 'north.example.k2.dev', port: 443, secure: true, token: 'tok', username: 'alice' }
const slug = (n: string): string => n.toLowerCase().replace(/[^a-z0-9]+/g, '-')
const project = (name: string) => ({
  id: `p-${slug(name)}`,
  name,
  handle: slug(name),
  path: `/Users/alice/Projects/${slug(name)}`,
  color: 'var(--color-accent)',
  focusGroupId: null,
  iconUrl: null,
  workspaces: [{ id: `w-${slug(name)}`, name: 'main', type: 'main', navVisible: 1, worktreePath: null }],
})
const onThis = (name: string) => ({ address: `${slug(name)}::local`, workspaceId: `p-${slug(name)}`, label: name })
const onNorth = (name: string) => ({ address: `${slug(name)}::north.example.k2.dev`, workspaceId: null, label: name })

/** Bakery: two agents here, then one on North Office (the third row). */
const SMALL = {
  hosts: [HOST],
  projects: ['Recipe book', 'Storefront', 'Front desk'].map(project),
  homes: [{ id: 'g1', name: 'Bakery', rows: [onThis('Recipe book'), onThis('Storefront'), onNorth('Order desk')] }],
}
/** Everything on this server: the line is the folder alone. */
const ONE = { hosts: [HOST], projects: SMALL.projects, homes: [{ id: 'g1', name: 'Bakery', rows: [onThis('Recipe book'), onThis('Storefront')] }] }
/** A folder far too long for its line, beside another server's agent. */
const DEEP = '/Users/alice/Projects/shared/customers/autumn-and-winter/catalogue-and-market-stalls/working-copies/recipe-book'
const LONG = { ...SMALL, projects: SMALL.projects.map((p) => (p.name === 'Recipe book' ? { ...p, path: DEEP } : p)) }
/** Long enough to scroll several screens. */
const LOCAL = ['Recipe book', 'Storefront', 'Colour library', 'Seed list', 'Front desk', 'Invoice archive', 'Weekly menu', 'Staff rota', 'Map of stalls']
const MANY = {
  hosts: [HOST],
  projects: LOCAL.map(project),
  homes: [
    { id: 'g1', name: 'Bakery', rows: [onThis('Recipe book'), onThis('Storefront'), onNorth('Oven timer'), onNorth('Order desk'), onNorth('Flour stock'), onNorth('Bread list')] },
    { id: 'g2', name: 'Studio work', rows: [onNorth('Print queue'), onThis('Colour library'), onNorth('Newsletter'), onNorth('Photo booth'), onNorth('Poster drafts'), onNorth('Type samples')] },
    { id: 'g3', name: 'Garden', rows: [onThis('Seed list'), onNorth('Watering plan'), onNorth('Greenhouse')] },
  ],
}

function luminance([r, g, b]: number[]): number {
  const c = [r, g, b].map((v) => {
    const s = v / 255
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4
  })
  return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}
const contrast = (a: number[], b: number[]): number => {
  const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p)
  return Math.round(((x + 0.05) / (y + 0.05)) * 100) / 100
}

/** The server's name on a row: its ink (the computed colour, over the
 *  ground by its alpha) against the ground, the most common colour painted
 *  in the box of the element that holds the name. */
async function serverName(page: Page, rowSel: string): Promise<{ ink: number[]; ground: number[]; ratio: number }> {
  const found = await page.evaluate(
    ([sel, name]) => {
      const row = document.querySelector(sel)!
      row.scrollIntoView({ block: 'nearest' })
      // The innermost element whose own words are the server's name.
      const holders = Array.from(row.querySelectorAll('*')).filter((e) => (e as HTMLElement).innerText?.trim() === name)
      const el = holders[holders.length - 1] as HTMLElement
      const c = document.createElement('canvas').getContext('2d', { willReadFrequently: true })!
      c.fillStyle = getComputedStyle(el).color
      c.fillRect(0, 0, 1, 1)
      let op = 1
      for (let x: Element | null = el; x; x = x.parentElement) op *= Number(getComputedStyle(x).opacity)
      const r = el.getBoundingClientRect()
      return { rgba: Array.from(c.getImageData(0, 0, 1, 1).data), op, box: [r.left, r.top, r.width, r.height] }
    },
    [rowSel, SERVER] as const,
  )
  const [x, y, w, h] = found.box
  const png = PNG.sync.read(await page.screenshot({ clip: { x, y, width: w, height: h } }))
  const count = new Map<string, number>()
  for (let i = 0; i < png.data.length; i += 4) {
    const k = `${png.data[i]},${png.data[i + 1]},${png.data[i + 2]}`
    count.set(k, (count.get(k) ?? 0) + 1)
  }
  const ground = [...count.entries()].sort((a, b) => b[1] - a[1])[0][0].split(',').map(Number)
  const a = (found.rgba[3] / 255) * found.op
  const ink = [0, 1, 2].map((i) => Math.round(found.rgba[i] * a + ground[i] * (1 - a)))
  return { ink, ground, ratio: contrast(ink, ground) }
}

const picked = (page: Page): Promise<string> =>
  page.evaluate(() => {
    const p = document.querySelector('[data-picked]')
    return p?.getAttribute('data-palette-home-row') ?? p?.getAttribute('data-palette-project') ?? ''
  })

describe('the Cmd+K palette in a real browser', () => {
  let browser: Browser
  let js: string
  let css: string
  beforeAll(async () => {
    const exe = process.env.CHROMIUM_PATH
    browser = await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }), args: ['--window-size=900,700'] })
    const b = await bundle()
    js = b.js
    css = await appCss(b.sources)
  }, 120_000)
  afterAll(async () => browser?.close())

  async function open(look: (typeof LOOKS)[number], seed: typeof SMALL, width = 900): Promise<Page> {
    const page = await (await browser.newContext({ viewport: { width, height: 700 } })).newPage()
    const errors: string[] = []
    page.on('pageerror', (e) => errors.push(String(e)))
    // A real origin, so the stores can read their storage.
    const html =
      `<!doctype html><html data-style="${look.style}" data-palette="${look.palette}" data-scheme="${look.scheme}"><head><style>html,body{height:100%;margin:0;background:var(--color-bg)}</style></head>` +
      `<body><div id="root"></div></body></html>`
    // The look as the app keeps it, read by its look store when it loads.
    await page.emulateMedia({ colorScheme: look.scheme })
    await page.addInitScript(([st, p, sc]) => {
      const keep: Record<string, string> = { 'k2.style.migrated-0-46-11-glass': '1', 'k2.style.migrated': '1', 'k2.style': st, 'k2.palette': p, ['k2.palette.' + sc]: p, 'k2.scheme': sc }
      for (const [k, v] of Object.entries(keep)) localStorage.setItem(k, v)
    }, [look.style, look.palette, look.scheme] as const)
    await page.route('http://palette.test/', (r) => r.fulfill({ body: html, contentType: 'text/html' }))
    await page.goto('http://palette.test/')
    // As text, not markup: the sheet may hold a "</style>" in a string.
    await page.addStyleTag({ content: css })
    await page.mouse.move(5, 690)
    await page.addScriptTag({ content: js })
    expect(errors, 'the page script failed to load').toEqual([])
    await page.evaluate((s) => (window as unknown as { palette: { mount(s: unknown): void } }).palette.mount(s), seed)
    await page.waitForSelector('[data-palette-home-row]')
    await page.waitForTimeout(300)
    expect(errors).toEqual([])
    // The app's look store keeps the look asked for.
    expect(await page.evaluate(() => [document.documentElement.dataset.style, document.documentElement.dataset.palette, document.documentElement.dataset.scheme])).toEqual([look.style, look.palette, look.scheme])
    return page
  }

  for (const look of LOOKS)
    it(`guard: ${look.key}: the server's name reads at 4.5:1 or more, on a normal row and on the picked row`, async () => {
      const page = await open(look, SMALL)
      const row = `[data-palette-home-row="order-desk::north.example.k2.dev"]`
      const normal = await serverName(page, row)
      await page.keyboard.press('ArrowDown')
      await page.keyboard.press('ArrowDown')
      expect(await picked(page)).toBe('order-desk::north.example.k2.dev')
      await page.waitForTimeout(200)
      const onPick = await serverName(page, row)
      console.log(`CONTRAST ${look.key} normal ${JSON.stringify(normal)} picked ${JSON.stringify(onPick)}`)
      expect(normal.ratio, `normal ${JSON.stringify(normal)}`).toBeGreaterThanOrEqual(4.5)
      expect(onPick.ratio, `picked ${JSON.stringify(onPick)}`).toBeGreaterThanOrEqual(4.5)
      await page.close()
    })

  for (const look of LOOKS)
    it(`guard: ${look.key}: with the pointer resting on the list, the arrows walk one row at a time, down to the last and back to the first`, async () => {
      const page = await open(look, MANY)
      const order = await page.evaluate(() =>
        Array.from(document.querySelectorAll('[data-picked], [data-palette-home-row], [data-palette-project]')).map(
          (e) => e.getAttribute('data-palette-home-row') ?? e.getAttribute('data-palette-project') ?? '',
        ),
      )
      const rows = [...new Set(order)]
      // The list must scroll for this to mean anything.
      const scrolls = await page.evaluate(() => {
        const list = document.querySelector('[data-palette-home-row]')!.parentElement!
        return list.scrollHeight > list.clientHeight + 200
      })
      expect(scrolls).toBe(true)
      // The pointer comes to rest over the middle of the list.
      const box = (await page.locator(`[data-palette-home-row="${rows[3]}"]`).boundingBox())!
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2, { steps: 4 })
      await page.waitForTimeout(150)
      let at = rows.indexOf(await picked(page))
      expect(at).toBe(3)
      const trail: string[] = []
      for (; at < rows.length - 1; at++) {
        await page.keyboard.press('ArrowDown')
        await page.waitForTimeout(60)
        trail.push(await picked(page))
      }
      for (; at > 0; at--) {
        await page.keyboard.press('ArrowUp')
        await page.waitForTimeout(60)
        trail.push(await picked(page))
      }
      const want = [...rows.slice(4), ...rows.slice(0, rows.length - 1).reverse()]
      expect(trail).toEqual(want)
      // Back at the first row, its section's heading shows too.
      const shows = await page.evaluate(() => {
        const head = document.querySelector('[data-palette-section]')!.getBoundingClientRect()
        const list = document.querySelector('[data-palette-home-row]')!.parentElement!.getBoundingClientRect()
        return head.top >= list.top - 0.5 && head.bottom <= list.bottom + 0.5
      })
      expect(shows).toBe(true)
      await page.close()
    })
  for (const look of LOOKS)
    it(`guard: ${look.key}: with two servers every agent row names its server, then the folder, whose end stays while the server's name stays whole`, async () => {
      for (const width of [900, 390]) {
        const page = await open(look, LONG, width)
        const m = await page.evaluate(() => {
          const row = (a: string) => document.querySelector(`[data-palette-home-row="${a}"]`)!
          const here = row('recipe-book::local')
          const there = row('order-desk::north.example.k2.dev')
          const folder = here.querySelector('[data-palette-folder]') as HTMLElement
          const text = folder.firstElementChild!.firstChild as Text
          const charBox = (i: number) => { const r = document.createRange(); r.setStart(text, i); r.setEnd(text, i + 1); return r.getBoundingClientRect() }
          const box = folder.getBoundingClientRect()
          const name = here.querySelector('[data-palette-place] .truncate') as HTMLElement
          return {
            hereServer: here.querySelector('[data-palette-place]')?.textContent,
            serverWhole: name.scrollWidth <= name.clientWidth,
            folderCut: folder.scrollWidth > folder.clientWidth,
            lastShows: charBox(text.length - 1).right <= box.right + 0.5 && charBox(text.length - 1).left >= box.left,
            firstHidden: charBox(0).left < box.left,
            sameStart: Math.abs(here.querySelector('[data-palette-place]')!.getBoundingClientRect().left - there.querySelector('[data-palette-place]')!.getBoundingClientRect().left) < 0.5,
          }
        })
        expect(m, `${width}px ${JSON.stringify(m)}`).toEqual({ hereServer: 'This computer', serverWhole: true, folderCut: true, lastShows: true, firstHidden: true, sameStart: true })
        await page.close()
      }
      const one = await open(look, ONE)
      const line = await one.evaluate(() => {
        const l = document.querySelector('[data-palette-home-row="recipe-book::local"] [data-palette-line]')!
        return [l.textContent, l.querySelector('[data-palette-place]') === null]
      })
      expect(line).toEqual(['/Users/alice/Projects/recipe-book', true])
      await one.close()
    })

  for (const look of LOOKS)
    it(`guard: ${look.key}: no match, however long the typed text, says so on one line with its closing quote, and never widens the panel`, async () => {
      for (const width of [900, 390]) {
        const page = await open(look, SMALL, width)
        const surface = () => page.evaluate(() => document.querySelector('[data-float="palette"]')!.getBoundingClientRect().width)
        const before = await surface()
        for (const typed of ['z'.repeat(240), 'no such agent anywhere on any server at all in this whole wide world of agents']) {
          await page.locator('input').fill(typed)
          await page.waitForTimeout(80)
          const m = await page.evaluate(() => {
            const empty = document.querySelector('[data-palette-empty]') as HTMLElement
            const [pre, typedEl, post] = Array.from(empty.children) as HTMLElement[]
            const s = document.querySelector('[data-float="palette"]')!.getBoundingClientRect()
            const r = (e: Element) => e.getBoundingClientRect()
            return {
              oneLine: Math.abs(r(pre).top - r(post).top) < 1 && Math.abs(r(typedEl).top - r(pre).top) < 1 && empty.getClientRects().length === 1,
              cutInside: typedEl.scrollWidth > typedEl.clientWidth,
              closeShows: r(post).right <= s.right - 8 && post.textContent === '”.',
              noKeys: !document.body.textContent!.includes('navigate'),
            }
          })
          expect(m, `${width}px ${typed.slice(0, 12)} ${JSON.stringify(m)}`).toEqual({ oneLine: true, cutInside: true, closeShows: true, noKeys: true })
          expect(await surface()).toBe(before)
        }
        await page.close()
      }
    })

  for (const look of LOOKS)
    it(`guard: ${look.key}: the picked row is ${look.style === 'glass' ? 'a rounded tile in from the sides, no edge' : 'the full width square bar'}, its words on the headings' left edge`, async () => {
      const page = await open(look, SMALL)
      const m = await page.evaluate(() => {
        const row = document.querySelector('[data-picked]') as HTMLElement
        const list = row.parentElement!.getBoundingClientRect()
        const r = row.getBoundingClientRect()
        const cs = getComputedStyle(row)
        const head = document.querySelector('[data-palette-section]') as HTMLElement
        const headLeft = head.getBoundingClientRect().left + parseFloat(getComputedStyle(head).paddingLeft)
        const avatarLeft = (row.firstElementChild as HTMLElement).getBoundingClientRect().left
        return { inLeft: r.left - list.left, inRight: list.right - r.right, radius: parseFloat(cs.borderTopLeftRadius), shadow: cs.boxShadow, edge: Math.abs(avatarLeft - headLeft) }
      })
      if (look.style === 'glass') {
        expect(m.inLeft, JSON.stringify(m)).toBeGreaterThanOrEqual(3)
        expect(m.inRight, JSON.stringify(m)).toBeGreaterThanOrEqual(3)
        expect(m.radius, JSON.stringify(m)).toBeGreaterThan(0)
        expect(m.shadow).toBe('none')
      } else {
        expect([m.inLeft, m.inRight, m.radius], JSON.stringify(m)).toEqual([0, 0, 0])
        expect(m.shadow).not.toBe('none')
      }
      expect(m.edge, JSON.stringify(m)).toBeLessThan(0.5)
      await page.close()
    })

  for (const look of LOOKS)
    it(`guard: ${look.key}: the typed word is heavier in the name, in its own colour, and no letter moves`, async () => {
      const page = await open(look, SMALL)
      const width = () =>
        page.evaluate(() => {
          const name = document.querySelector('[data-palette-home-row="storefront::local"] .text-xs') as HTMLElement
          const r = document.createRange()
          r.selectNodeContents(name)
          return r.getBoundingClientRect().width
        })
      const plain = await width()
      await page.locator('input').fill('front')
      await page.waitForTimeout(80)
      const marked = await width()
      const mark = await page.evaluate(() => {
        const m = document.querySelector('[data-palette-home-row="storefront::local"] [data-palette-match]') as HTMLElement
        const cs = getComputedStyle(m)
        return { text: m.textContent, stroke: parseFloat(cs.webkitTextStrokeWidth), same: cs.color === getComputedStyle(m.parentElement!).color }
      })
      expect(mark.text).toBe('front')
      expect(mark.stroke).toBeGreaterThan(0)
      expect(mark.same).toBe(true)
      expect(Math.abs(marked - plain), `${plain} -> ${marked}`).toBeLessThan(0.01)
      await page.close()
    })
})
