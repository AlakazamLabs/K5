// The hidden sidebar's edge zone on REAL boxes, in full Chromium: the live
// EdgePeek (React, its effects, its stylesheet and Desktop mode's grid) in
// the two layouts it sits in. The zone must be as tall as the room's area
// beside it, start where it starts (under the top bar; in Desktop mode under
// the window buttons' strip) and above the bottom bar, and a rest in it must
// open the sidebar. Boxes faked in jsdom can't show a band that was never
// measured, so this measures the browser's own.
//
//   bun run test:chromium   (npx playwright install chromium first)
//
// CHROMIUM_PATH runs it in another build of Chrome.

import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { build, type Plugin } from 'esbuild'
import { chromium, type Browser, type Page } from 'playwright'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'

const here = resolve(__dirname)
const renderer = resolve(__dirname, '../..')

/** What the peek reads from the app, held still: a room in front, nobody
 *  needing you, no dialog, no zoom store, no Browser pages. The peek, its
 *  box, its rules, the resize edge and the zoom helpers are the real ones. */
const STUBS: Record<string, string> = {
  './edge-peek-needs-you': `export const useNeedsYouNames = () => ''; export const needsYouTip = () => undefined`,
  './joined-agents': `export const useJoinedAgents = () => ({ ids: [], leaving: [], asking: false })`,
  '@/lib/page-layers': `export const setPageStrip = () => {}`,
  '@/stores/sidebar': `export const isSidebarResizing = () => false`,
  '@/lib/home-pick': `export const useHomePick = () => {}`,
  '@/stores/projects': `export const useProjectsStore = (sel) => sel({ activeWorkspaceId: null })`,
  '@/lib/desktop-mode/on-screen': `export const useDesktopOnScreen = () => true`,
  '@/components/DesktopMode/DesktopOverview': `export const useDesktopOverviewStore = (sel) => sel({ open: false })`,
  '@/lib/workspace-switch-focus': `export const isModalOpen = () => false`,
  '@/lib/page-held': `export const pageHeld = () => false; export const elementAt = () => null`,
  '@/hooks/useReducedMotion': `export const useReducedMotion = () => false`,
  '@/lib/tip': `export const useTip = () => (t) => t ?? undefined`,
  '@/lib/browser-overlay': `export const overlayClaims = () => []; export const subscribeOverlayClaims = () => () => {}; export const useBrowserOverlay = () => {}`,
  './NavTile': `import { createElement, forwardRef } from 'react'; export const NavTile = forwardRef((p, ref) => createElement('div', { ...p, ref, 'data-nav-tile': '' }))`,
}

const appPaths: Plugin = {
  name: 'edge-peek-page',
  setup(b) {
    b.onResolve({ filter: /.*/ }, (args) => (args.path in STUBS ? { path: args.path, namespace: 'stub' } : undefined))
    b.onLoad({ filter: /.*/, namespace: 'stub' }, (args) => ({ contents: STUBS[args.path], loader: 'js', resolveDir: here }))
    // `@/…` resolves to src/renderer, as in the app's Vite config.
    b.onResolve({ filter: /^@\// }, (args) => b.resolve(`./${args.path.slice(2)}`, { resolveDir: renderer, kind: args.kind }))
  },
}

async function bundle(): Promise<string> {
  const entry = `
    import { createElement as h } from 'react'
    import { createRoot } from 'react-dom/client'
    import { EdgePeek } from './EdgePeek'
    const peek = () => h(EdgePeek, { width: 260 }, h('div', { 'data-tiles': '' }, 'tiles'))
    const LAYOUTS = {
      // The Server view: the top bar above the row, the room's area beside the slot.
      plain: () => h('div', { style: { display: 'flex', flexDirection: 'column', height: '100%' } },
        h('div', { style: { height: '38px', flex: 'none' } }),
        h('div', { 'data-rail-hidden': '', style: { position: 'relative', display: 'flex', flex: '1', overflow: 'hidden' } },
          peek(),
          h('div', { 'data-call-tile-area': '', style: { flex: '1', minWidth: '0' } }))),
      // Desktop mode on macOS or Linux: the window buttons' strip over the
      // desktop, the bottom bar end to end.
      desktop: () => h('div', {
          'data-desktop-shell': '', 'data-sidebar-top': '', 'data-lights': 'sidebar', 'data-rail-hidden': '',
          style: { position: 'relative', height: '100%', overflow: 'hidden' },
        },
        peek(),
        h('div', { 'data-call-tile-area': '', style: { minHeight: '0' } }),
        h('div', { 'data-desktop-sidebar-top': '', style: { height: '38px' } }),
        h('div', { 'data-desktop-bar': '', style: { height: '48px' } })),
    }
    window.mountPeek = (name) => {
      const el = document.getElementById('root')
      createRoot(el).render(LAYOUTS[name]())
    }
  `
  const out = await build({
    stdin: { contents: entry, resolveDir: here, loader: 'ts' },
    bundle: true,
    write: false,
    format: 'iife',
    target: 'es2022',
    jsx: 'automatic',
    loader: { '.css': 'empty' },
    define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env.DEV': 'false' },
    plugins: [appPaths],
  })
  return out.outputFiles[0].text
}

const CSS = ['../DesktopMode/desktop-mode.css', '../DesktopMode/desktop-lights.css', './edge-peek.css']
  .map((p) => readFileSync(resolve(here, p), 'utf8'))
  .join('\n')

interface Measure {
  zoneTop: number
  zoneHeight: number
  areaTop: number
  areaHeight: number
}

async function measure(page: Page): Promise<Measure> {
  return page.evaluate(() => {
    const z = document.querySelector('[data-edge-peek-zone]')!.getBoundingClientRect()
    const a = document.querySelector('[data-call-tile-area]')!.getBoundingClientRect()
    return { zoneTop: z.top, zoneHeight: z.height, areaTop: a.top, areaHeight: a.height }
  })
}

describe('the hidden sidebar’s edge zone on real boxes', () => {
  let browser: Browser
  let script: string
  beforeAll(async () => {
    const exe = process.env.CHROMIUM_PATH
    browser = await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }), args: ['--window-size=1200,800', '--hide-scrollbars'] })
    script = await bundle()
  }, 120_000)
  afterAll(async () => browser?.close())

  for (const layout of ['plain', 'desktop'] as const)
    it(`guard: ${layout === 'plain' ? 'the Server view' : 'Desktop mode'}: the zone is the room's area's height, from its top, and a rest in it opens the sidebar`, async () => {
      const page = await (await browser.newContext({ viewport: { width: 1200, height: 800 } })).newPage()
      const errors: string[] = []
      page.on('pageerror', (e) => errors.push(String(e)))
      await page.setContent(`<!doctype html><html><head><style>html,body,#root{height:100%;margin:0} ${CSS}</style></head><body><div id="root"></div></body></html>`)
      await page.addScriptTag({ content: script })
      await page.evaluate((name) => (window as unknown as { mountPeek: (n: string) => void }).mountPeek(name), layout)
      await page.waitForSelector('[data-edge-peek-zone]')
      await page.waitForTimeout(100)
      const m = await measure(page)
      expect(errors).toEqual([])
      expect(m.areaHeight, JSON.stringify(m)).toBeGreaterThan(0)
      expect(m.areaTop, JSON.stringify(m)).toBeGreaterThan(30) // under the top bar or the buttons' strip
      expect(m.zoneHeight, JSON.stringify(m)).toBeGreaterThan(0)
      expect(Math.abs(m.zoneHeight - m.areaHeight), JSON.stringify(m)).toBeLessThan(1)
      expect(Math.abs(m.zoneTop - m.areaTop), JSON.stringify(m)).toBeLessThan(1)

      // In the window, then a rest at the edge, half way down the room's area.
      const y = m.areaTop + m.areaHeight / 2
      await page.mouse.move(400, y)
      await page.mouse.move(3, y)
      await page.waitForTimeout(400)
      expect(await page.$('[data-edge-peek-box] [data-tiles]')).not.toBeNull()
      expect(await page.$('[data-edge-peek-panel][data-shown]')).not.toBeNull()
      await page.close()
    })

  it('guard: an agent picked with the mouse: the sidebar stays wholly over the page that opens, focus is the page\'s, and it goes once the pointer leaves', async () => {
    const page = await (await browser.newContext({ viewport: { width: 1200, height: 800 } })).newPage()
    await page.setContent(`<!doctype html><html><head><style>html,body,#root{height:100%;margin:0} ${CSS}</style></head><body><div id="root"></div></body></html>`)
    await page.addScriptTag({ content: script })
    await page.evaluate(() => (window as unknown as { mountPeek: (n: string) => void }).mountPeek('plain'))
    await page.waitForSelector('[data-edge-peek-zone]')
    await page.mouse.move(400, 400)
    await page.mouse.move(3, 400)
    await page.waitForSelector('[data-edge-peek-panel][data-shown]')
    await page.waitForTimeout(400)
    // A row; pressed, it opens a page that fills the room and takes focus.
    await page.evaluate(() => {
      const row = document.createElement('button')
      row.setAttribute('data-project-id', 'p')
      row.setAttribute('style', 'position:absolute;left:20px;top:100px;width:150px;height:40px')
      row.addEventListener('click', () => {
        const room = document.createElement('div')
        room.setAttribute('data-new-room', '')
        room.setAttribute('style', 'position:absolute;inset:0;z-index:5')
        room.innerHTML = '<textarea></textarea>'
        document.querySelector('[data-call-tile-area]')!.appendChild(room)
        room.querySelector('textarea')!.focus()
      })
      document.querySelector('[data-edge-peek-panel]')!.appendChild(row)
    })
    await page.mouse.move(60, 520)
    const r = (await page.locator('[data-project-id="p"]').boundingBox())!
    await page.mouse.click(r.x + 30, r.y + 20)
    await page.waitForTimeout(1000)
    const over = await page.evaluate(() => {
      const b = document.querySelector('[data-edge-peek-box]')!.getBoundingClientRect()
      const points = [0.02, 0.5, 0.98].flatMap((x) => [0.02, 0.5, 0.98].map((y) => [b.left + b.width * x, b.top + b.height * y]))
      return { shown: !!document.querySelector('[data-edge-peek-panel][data-shown]'), covered: points.filter(([x, y]) => !document.elementFromPoint(x, y)?.closest('[data-edge-peek-box]')).length, focus: document.activeElement?.tagName, room: !!document.querySelector('[data-new-room]') }
    })
    expect(over).toEqual({ shown: true, covered: 0, focus: 'TEXTAREA', room: true })
    await page.mouse.move(700, 400)
    await page.waitForSelector('[data-edge-peek-box]', { state: 'detached' })
    expect(await page.evaluate(() => document.activeElement?.tagName)).toBe('TEXTAREA')
    await page.close()
  })
})
