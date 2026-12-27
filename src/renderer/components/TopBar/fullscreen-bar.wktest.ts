// The top bar in macOS full screen, on REAL boxes, in WebKit (the Mac app's
// engine) and full Chromium: the live TopBar, its stylesheets and tokens,
// at app zoom 50, 100, 150 and 200 %. macOS takes the window buttons away
// in full screen, and the bar gives their room back: its first item moves
// to the bar's own start padding; back out, it is after the buttons' room
// again (the spacer and the cluster's 14px gap). Linux draws its own
// buttons and keeps them.
//
//   bun run test:webkit   (npx playwright install webkit chromium first)

import { readFileSync, readdirSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, join, resolve } from 'node:path'
import { build, type Plugin } from 'esbuild'
import { chromium, webkit, type Browser, type BrowserType, type Page } from 'playwright'
import { compile } from 'tailwindcss'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { BAR_PICKER } from './top-bar-merge'
import { NO_GLOB } from '../Layout/page-defines'

const require = createRequire(import.meta.url)
const renderer = resolve(__dirname, '../..')
const root = resolve(renderer, '../..')

const plugin: Plugin = {
  name: 'fullscreen-bar-page',
  setup(b) {
    b.onResolve({ filter: /\?raw$/ }, async (a) => {
      const r = await b.resolve(a.path.replace(/\?raw$/, ''), { resolveDir: a.resolveDir, kind: a.kind })
      return r.errors.length ? { errors: r.errors } : { path: r.path, namespace: 'raw' }
    })
    b.onLoad({ filter: /.*/, namespace: 'raw' }, (a) => ({ contents: readFileSync(a.path, 'utf8'), loader: 'text' }))
    b.onResolve({ filter: /\?(url|worker)/ }, (a) => ({ path: a.path, namespace: 'none' }))
    b.onLoad({ filter: /.*/, namespace: 'none' }, () => ({ contents: `export default ''`, loader: 'js' }))
  },
}

const ENTRY = `
  import { createElement as h } from 'react'
  import { createRoot } from 'react-dom/client'
  import TopBar from '@/components/TopBar/TopBar'
  import { usePageViewStore } from '@/stores/page-view'
  import { useConnectHostStore } from '@/stores/connect-host'
  import { applyAppZoomToDocument } from '@/lib/app-zoom'
  import { stoplightSpacerPx } from '@/lib/traffic-lights'
  import { setMacFullscreen } from '@/lib/mac-fullscreen'
  window.fullscreen = (on) => setMacFullscreen(on)
  window.zoomTo = (z) => {
    window.__k2Zoom = z
    applyAppZoomToDocument(z)
    const inset = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--inset-window')) || 0
    document.documentElement.style.setProperty('--k2-stoplight-spacer', stoplightSpacerPx(z, inset) + 'px')
  }
  window.mount = () => {
    useConnectHostStore.setState({ connectionStatus: 'connected' })
    usePageViewStore.getState().setPage('agents')
    createRoot(document.getElementById('root')).render(h('div', { style: { padding: 'var(--inset-window)' } }, h(TopBar, { projectName: 'atlas', workspaceName: 'main' })))
  }
`

async function bundle(): Promise<string> {
  const out = await build({
    stdin: { contents: ENTRY, resolveDir: renderer, loader: 'ts' },
    bundle: true,
    write: false,
    format: 'iife',
    target: 'es2022',
    jsx: 'automatic',
    logLevel: 'silent',
    outdir: root,
    loader: { '.css': 'empty', '.png': 'dataurl', '.svg': 'dataurl', '.wasm': 'empty', '.woff': 'empty', '.woff2': 'empty' },
    define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env': JSON.stringify({ DEV: false, PROD: true, MODE: 'production' }), 'import.meta.url': '"http://app.test/"', 'import.meta.hot': 'undefined', ...NO_GLOB },
    alias: {
      '@': renderer,
      '@shared': resolve(root, 'src/shared'),
      '@k2/activity': resolve(root, 'sdk/activity/src/core.ts'),
      '@k2/mail-reader': resolve(root, 'sdk/mail-reader/src/index.ts'),
      '@k2/mpc-client': resolve(root, 'vendor/k2-mpc-base/client/src/index.ts'),
    },
    plugins: [plugin],
  })
  return out.outputFiles.find((f) => f.path.endsWith('.js'))!.text
}

async function appCss(): Promise<string> {
  const compiler = await compile(readFileSync(resolve(renderer, 'globals.css'), 'utf8'), {
    base: renderer,
    loadStylesheet: async (id: string, base: string) => {
      const path = id === 'tailwindcss' ? require.resolve('tailwindcss/index.css') : resolve(base, id)
      return { path, base: dirname(path), content: readFileSync(path, 'utf8') }
    },
  })
  const words = new Set<string>()
  const own: string[] = []
  for (const dir of ['TopBar', 'ui', 'icons', 'common', 'Layout'])
    for (const f of readdirSync(join(renderer, 'components', dir))) {
      const path = join(renderer, 'components', dir, f)
      if (/\.tsx?$/.test(f) && !/test\.tsx?$/.test(f)) for (const w of readFileSync(path, 'utf8').split(/[\s"'`]+/)) words.add(w)
      else if (/\.css$/.test(f)) own.push(readFileSync(path, 'utf8'))
    }
  return [compiler.build([...words]).replace(/@font-face\s*\{[^}]*\}/g, ''), ...own].join('\n')
}

interface Facts { first: number; pad: number; spacer: number | null; zoom: number }
/** The bar's first item after the buttons' room, from the bar's own left
 *  edge, in CSS px; the bar's start padding; the spacer's width now. */
const facts = (page: Page): Promise<Facts> =>
  page.evaluate(() => {
    const zoom = (window as unknown as { __k2Zoom?: number }).__k2Zoom ?? 1
    const probe = document.createElement('div')
    probe.style.cssText = 'position:fixed;left:0;top:0;width:100px;height:1px;visibility:hidden'
    document.body.appendChild(probe)
    const css = 100 / probe.getBoundingClientRect().width
    probe.remove()
    const bar = document.querySelector('[data-chrome="bar"]') as HTMLElement
    const spacer = bar.querySelector('.k2-stoplight-spacer') as HTMLElement | null
    const cluster = (spacer ?? bar.querySelector('[aria-label="Window controls"]'))!.parentElement!
    const kids = Array.from(cluster.children) as HTMLElement[]
    const from = spacer ? kids.indexOf(spacer) + 1 : 0
    const first = kids.slice(from).find((k) => !k.matches('[aria-label="Window controls"]') && getComputedStyle(k).position !== 'absolute' && k.getBoundingClientRect().width > 0)!
    return {
      zoom,
      first: (first.getBoundingClientRect().left - bar.getBoundingClientRect().left) * css,
      pad: parseFloat(getComputedStyle(bar).paddingLeft),
      spacer: spacer ? spacer.getBoundingClientRect().width * css : null,
    }
  })

const ENGINES: Array<[string, BrowserType]> = [['WebKit', webkit], ['Chromium', chromium]]

for (const [engine, type] of ENGINES)
  describe(`${engine}: the top bar uses the window buttons' room in macOS full screen`, () => {
    let browser: Browser
    let script: string
    let css: string
    beforeAll(async () => {
      browser = await type.launch(type === chromium ? { channel: 'chromium' } : {})
      ;[script, css] = await Promise.all([bundle(), appCss()])
    }, 180_000)
    afterAll(async () => browser?.close())

    async function open(style: 'terminal' | 'glass', os: 'mac' | 'linux', zoom: number, motion: 'reduce' | 'no-preference' = 'reduce'): Promise<Page> {
      const context = await browser.newContext({ viewport: { width: 1600, height: 600 }, reducedMotion: motion })
      const page = await context.newPage()
      page.on('close', () => void context.close().catch(() => {}))
      const errors: string[] = []
      page.on('pageerror', (e) => errors.push(String(e.stack ?? e).slice(0, 600)))
      await page.route('**/*', (r) => r.fulfill({ status: 200, contentType: 'text/html', body: '<!doctype html><html><body></body></html>' }))
      await page.goto('http://app.test/')
      const palette = style === 'terminal' ? 'charcoal' : 'obsidian'
      // The look as the app stores it: its own store puts that back as it loads.
      await page.evaluate(([st, p]) => {
        for (const [k, v] of Object.entries({ 'k2.style.migrated-0-46-11-glass': '1', 'k2.style.migrated': '1', 'k2.style': st, 'k2.palette': p, 'k2.palette.dark': p, 'k2.scheme': 'dark' })) localStorage.setItem(k, v)
      }, [style, palette] as const)
      await page.setContent(`<!doctype html><html data-style="${style}" data-scheme="dark" data-palette="${palette}"><head><style>html,body,#root{height:100%;margin:0} ${css}</style></head><body><div id="root"></div></body></html>`)
      await page.evaluate((os) => {
        const never = (): Promise<never> => new Promise(() => {})
        Object.assign(window, {
          __TAURI_INTERNALS__: { invoke: never, transformCallback: () => 0, metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main', windowLabel: 'main' } } },
          fetch: never,
        })
        const [platform, agent] = os === 'mac' ? ['MacIntel', 'Macintosh; Intel Mac OS X 10_15_7'] : ['Linux x86_64', 'X11; Linux x86_64']
        Object.defineProperty(navigator, 'platform', { value: platform })
        Object.defineProperty(navigator, 'userAgent', { value: `Mozilla/5.0 (${agent})` })
      }, os)
      await page.addScriptTag({ content: script })
      await page.evaluate((z) => (window as unknown as { zoomTo: (z: number) => void }).zoomTo(z), zoom)
      await page.evaluate(() => (window as unknown as { mount: () => void }).mount())
      await page.waitForSelector('[data-chrome="bar"]')
      await page.waitForTimeout(200)
      expect(await page.evaluate(() => document.documentElement.dataset.style)).toBe(style)
      expect(errors).toEqual([])
      return page
    }
    const fullscreen = async (page: Page, on: boolean): Promise<void> => {
      await page.evaluate((on) => (window as unknown as { fullscreen: (on: boolean) => void }).fullscreen(on), on)
      await page.waitForTimeout(120)
    }

    for (const style of ['terminal', 'glass'] as const)
      for (const zoom of [0.5, 1, 1.5, 2])
        it(`guard: ${style}, ${zoom * 100}%: in full screen the first item is at the bar's start padding; out of it, after the buttons' room`, async () => {
          const page = await open(style, 'mac', zoom)
          const windowed = await facts(page)
          const what = (s: string, f: Facts): string => `${s}: ${JSON.stringify(f)}`
          expect(windowed.pad, what('the bar keeps its padding', windowed)).toBeGreaterThan(0)
          expect(windowed.first, what('windowed', windowed)).toBeCloseTo(windowed.pad + windowed.spacer! + 14, 0)
          await fullscreen(page, true)
          const full = await facts(page)
          expect(full.pad, what('the same padding in full screen', full)).toBe(windowed.pad)
          expect(full.spacer, what('full screen', full)).toBeCloseTo(0, 1)
          expect(full.first, what('full screen', full)).toBeCloseTo(full.pad, 0)
          await fullscreen(page, false)
          const back = await facts(page)
          expect(back.first, what('back', back)).toBeCloseTo(windowed.first, 1)
          await page.close()
        })

    for (const motion of ['reduce', 'no-preference'] as const)
      for (const zoom of [1, 1.5])
        it(`guard: terminal, ${zoom * 100}%, ${motion === 'reduce' ? 'reduced motion' : 'gliding'}: the frame round the server picker and the tabs is with them in every painted frame, into full screen and out`, async () => {
          const page = await open('terminal', 'mac', zoom, motion)
          await page.waitForSelector('[data-k2-merge="bar-fill"][d]', { state: 'attached', timeout: 5000 })
          // As macOS does it: the window has its size before the app hears of it.
          await page.setViewportSize({ width: 1800, height: 700 })
          await page.waitForTimeout(300)
          /** Each frame as painted (a task after it): where the picker is, and the frame from it. */
          const turn = (on: boolean): Promise<Array<{ picker: number; off: number }>> =>
            page.evaluate(async ([sel, on]) => {
              const at = (): { picker: number; off: number } => {
                const picker = document.querySelector(sel)!.getBoundingClientRect().left
                return { picker, off: document.querySelector('[data-k2-merge="bar-fill"]')!.getBoundingClientRect().left - picker }
              }
              const painted = (): Promise<void> => new Promise((r) => requestAnimationFrame(() => { const c = new MessageChannel(); c.port1.onmessage = () => r(); c.port2.postMessage(0) }))
              await painted()
              const seen = [at()]
              ;(window as unknown as { fullscreen: (on: boolean) => void }).fullscreen(on)
              for (let i = 0; i < 30; i++) {
                await painted()
                seen.push(at())
              }
              return seen
            }, [BAR_PICKER, on] as const)
          for (const on of [true, false]) {
            const seen = await turn(on)
            const what = JSON.stringify({ on, seen: seen.slice(0, 14).map((f) => [Math.round(f.picker * 10) / 10, Math.round(f.off * 10) / 10]) })
            expect(Math.abs(seen[0].picker - seen.at(-1)!.picker), what).toBeGreaterThan(40)
            if (on && motion !== 'reduce') expect(new Set(seen.map((f) => Math.round(f.picker))).size, what).toBeGreaterThan(3)
            for (const f of seen) expect(Math.abs(f.off - seen[0].off), what).toBeLessThanOrEqual(1)
          }
          await page.close()
        })

    it('guard: Linux keeps its own buttons in full screen (the system is never asked there, and nothing moves)', async () => {
      const page = await open('terminal', 'linux', 1)
      const before = await facts(page)
      await fullscreen(page, true)
      // Set by hand here; on Linux the app never sets it, and the bar has no spacer to empty.
      const after = await facts(page)
      expect(after.first).toBeCloseTo(before.first, 1)
      expect(after.spacer).toBeNull()
      await page.close()
    })
  })
