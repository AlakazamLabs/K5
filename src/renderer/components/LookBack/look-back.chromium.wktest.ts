// "Your 2026" in a real browser: every scene with made-up answers, wide and as
// narrow as a phone, light and dark, with one agent and with sixty. Checks what
// only a browser knows: the words fit their window, the figures' room isn't
// squeezed away, nothing covers the buttons, and no script error.
//
//   bun run test:chromium   (npx playwright install chromium first)
//
// CHROMIUM_PATH runs it in another build of Chrome; LOOK_BACK_SHOTS=<folder>
// also saves a picture of every scene.

import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { build, type Plugin } from 'esbuild'
import { chromium, type Browser, type Page } from 'playwright'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { EMPTY_SAMPLE, LOGIN_UNKNOWN_SAMPLE, lookBackSample } from '../../test-utils/look-back-sample'

const here = resolve(__dirname)
const renderer = resolve(__dirname, '../..')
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
  name: 'look-back-page',
  setup(b) {
    b.onResolve({ filter: /^@tauri-apps\// }, (a) => ({ path: a.path, namespace: 'tauri' }))
    b.onLoad({ filter: /.*/, namespace: 'tauri' }, () => ({ contents: TAURI, loader: 'js' }))
    b.onResolve({ filter: /^@\// }, (a) => b.resolve(`./${a.path.slice(2)}`, { resolveDir: renderer, kind: a.kind }))
    b.onResolve({ filter: /^@shared\// }, (a) => b.resolve(`./${a.path.slice(8)}`, { resolveDir: resolve(renderer, '../shared'), kind: a.kind }))
  },
}
const ENTRY = `
  import { createElement as h } from 'react'
  import { createRoot } from 'react-dom/client'
  import { LookBackStory } from './LookBackStory'
  import { parseLookBack } from '@/lib/look-back/doc'
  import { readBrandLook } from '@/lib/look-back/brand-tone'
  import { makePicture } from '@/lib/look-back/picture'
  import { APP_LOGO } from '@/lib/app-logo'
  import { PRODUCT_NAME, logoSpellsName } from '@/lib/brand'
  import { applyAppZoomToDocument } from '@/lib/app-zoom'
  window.zoomTo = (z) => { window.__k2Zoom = z; applyAppZoomToDocument(z) }
  let root = null
  window.play = async (raw, dark, still) => {
    root?.unmount()
    const brand = { ...(await readBrandLook(APP_LOGO)), spelled: logoSpellsName() }
    const doc = parseLookBack(raw)
    window.savePicture = async (names, form) => {
      const blob = await makePicture(doc, { brand, product: PRODUCT_NAME, names }, form)
      return new Promise((done) => { const r = new FileReader(); r.onload = () => done(r.result); r.readAsDataURL(blob) })
    }
    root = createRoot(document.getElementById('root'))
    root.render(h(LookBackStory, { doc, brand, product: PRODUCT_NAME, dark, still, onClose: () => {}, onSave: async () => 'downloads', onPickLogin: () => {} }))
    return brand.tone
  }
`

/** What the look back takes from the app's own stylesheet: the window's size
 *  under the app zoom, and the shared checkbox. */
function appCss(): string {
  const css = readFileSync(resolve(renderer, 'globals.css'), 'utf8')
  const sizes = css.match(/--k2-v[wh]: calc\(100v[wh] \/ var\(--k2-app-zoom, 1\)\);/g) ?? []
  const [from, to] = [css.indexOf('/* Shared form controls:'), css.indexOf('.k2-radio:disabled,')]
  if (sizes.length !== 2 || from < 0 || to < from) throw new Error('globals.css: the window sizes or the shared controls have moved')
  return `:root{${sizes.join('')}}${css.slice(from, to)}`
}

const SHOTS = process.env.LOOK_BACK_SHOTS
let browser: Browser
let page: Page
const errors: string[] = []

beforeAll(async () => {
  const out = await build({
    stdin: { contents: ENTRY, resolveDir: here, loader: 'ts' },
    bundle: true,
    write: false,
    format: 'iife',
    target: 'es2022',
    jsx: 'automatic',
    loader: { '.css': 'empty', '.svg': 'dataurl', '.png': 'dataurl' },
    define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env': JSON.stringify({ DEV: false, PROD: true, MODE: 'production', VITE_WEB: 'true' }) },
    plugins: [appPaths],
    logLevel: 'silent',
  })
  browser = await chromium.launch({ headless: true, chromiumSandbox: true, ...(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {}) })
  page = await browser.newPage()
  const note = (line: string): void => {
    errors.push(line)
    console.error(`the page says: ${line}`)
  }
  page.on('pageerror', (e) => note(String(e)))
  page.on('console', (m) => {
    if (m.type() === 'error') note(m.text())
  })
  await page.setContent(`<!doctype html><html><head><style>*{box-sizing:border-box}body{margin:0}button{font:inherit}${appCss()}${readFileSync(resolve(here, 'look-back.css'), 'utf8')}</style></head><body><div id="root"></div></body></html>`)
  await page.addScriptTag({ content: out.outputFiles[0].text })
  // Without it no test here can say anything: one failure, with the reason.
  const up = await page.evaluate(() => typeof (window as never as { play?: unknown }).play === 'function')
  if (!up) throw new Error(`the look back's page didn't start: ${errors.join(' | ') || 'no error was reported'}`)
}, 120_000)
afterAll(async () => {
  await browser?.close()
})

interface Case {
  name: string
  raw: unknown
  size: [number, number]
  dark?: boolean
  still?: boolean
  /** The app zoom (Cmd+= / Cmd+-). */
  zoom?: number
}
const WIDE: [number, number] = [1440, 900]
const PHONE: [number, number] = [390, 844]
const CASES: Case[] = [
  { name: 'wide-light', raw: lookBackSample(), size: WIDE },
  { name: 'wide-dark', raw: lookBackSample(), size: WIDE, dark: true },
  { name: 'phone-light', raw: lookBackSample(), size: PHONE },
  { name: 'phone-dark', raw: lookBackSample(), size: PHONE, dark: true },
  { name: 'low-window', raw: lookBackSample(), size: [1280, 640] },
  { name: 'small-window', raw: lookBackSample({ pages: 5 }), size: [800, 600] },
  { name: 'pages-light', raw: lookBackSample({ pages: 5 }), size: WIDE },
  { name: 'pages-dark', raw: lookBackSample({ pages: 5 }), size: WIDE, dark: true },
  { name: 'pages-phone', raw: lookBackSample({ pages: 5 }), size: PHONE, dark: true },
  { name: 'pages-many', raw: lookBackSample({ pages: 1240 }), size: PHONE },
  { name: 'pages-still', raw: lookBackSample({ pages: 5 }), size: [800, 600], still: true, dark: true },
  { name: 'still', raw: lookBackSample(), size: WIDE, still: true },
  { name: 'zoom-125', raw: lookBackSample(), size: WIDE, zoom: 1.25 },
  { name: 'zoom-80', raw: lookBackSample(), size: WIDE, zoom: 0.8 },
  { name: 'zoom-125-begun', raw: EMPTY_SAMPLE, size: WIDE, zoom: 1.25 },
  { name: 'one-agent', raw: lookBackSample({ agents: 1 }), size: WIDE },
  { name: 'three-agents', raw: lookBackSample({ agents: 3 }), size: WIDE },
  { name: 'thirty-agents', raw: lookBackSample({ agents: 30 }), size: WIDE },
  { name: 'sixty-agents', raw: lookBackSample({ agents: 60 }), size: WIDE, dark: true },
  { name: 'sixty-agents-phone', raw: lookBackSample({ agents: 60 }), size: PHONE },
  { name: 'quiet-year', raw: lookBackSample({ quiet: true }), size: WIDE },
  { name: 'long-names', raw: lookBackSample({ longNames: true }), size: WIDE, dark: true },
  { name: 'long-names-phone', raw: lookBackSample({ longNames: true }), size: PHONE },
  { name: 'member', raw: lookBackSample({ member: true }), size: WIDE },
  { name: 'member-phone', raw: lookBackSample({ member: true }), size: PHONE, dark: true },
  { name: 'begun', raw: EMPTY_SAMPLE, size: WIDE },
  { name: 'begun-phone', raw: EMPTY_SAMPLE, size: PHONE },
  { name: 'whose', raw: LOGIN_UNKNOWN_SAMPLE, size: WIDE },
  { name: 'whose-phone', raw: LOGIN_UNKNOWN_SAMPLE, size: PHONE, dark: true },
]

describe('Your 2026 in a browser', () => {
  for (const c of CASES) {
    it(`fits: ${c.name}`, async () => {
      errors.length = 0
      await page.setViewportSize({ width: c.size[0], height: c.size[1] })
      await page.emulateMedia({ reducedMotion: c.still ? 'reduce' : 'no-preference' })
      await page.evaluate((z) => (window as never as { zoomTo: (z: number) => void }).zoomTo(z), c.zoom ?? 1)
      const tone = await page.evaluate(([raw, dark, still]) => (window as never as { play: (...a: unknown[]) => Promise<{ top: string }> }).play(raw, dark, still), [c.raw, c.dark === true, c.still === true] as const)
      expect(tone.top).toMatch(/^#[0-9a-f]{6}$/i)
      await page.waitForSelector('[data-look-back]')
      const scenes = Math.max(1, await page.locator('.lb-steps button').count())
      for (let i = 0; i < scenes; i++) {
        await page.waitForTimeout(c.still ? 200 : 3600)
        const id = await page.locator('[data-look-back]').getAttribute('data-look-back')
        const where = `${c.name}, ${id}`
        if (SHOTS && c.name === 'still') console.log(`READ OUT ${id}\n${await page.locator('[data-look-back]').ariaSnapshot()}`)
        if (SHOTS) await page.screenshot({ path: `${SHOTS}/${c.name}-${i + 1}-${id}.jpg`, type: 'jpeg', quality: 72 })
        const m = await page.evaluate(() => {
          const box = (s: string): DOMRect => document.querySelector(s)!.getBoundingClientRect()
          const [room, words, foot, head] = ['.lb-room', '.lb-text', '.lb-foot', '.lb-head'].map(box)
          const n = (document.querySelector('.lb-pair') ?? document.querySelector('.lb-number'))?.getBoundingClientRect() ?? null
          return { room: [room.width, room.height, room.bottom], words: [words.left, words.top, words.right, words.bottom], foot: [foot.top, foot.bottom], head: head.bottom, number: n && [n.left, n.top, n.right, n.bottom], wide: innerWidth, high: innerHeight }
        })
        expect(m.words[2], `${where}: words inside the window`).toBeLessThanOrEqual(m.wide)
        expect(m.words[3], `${where}: words above the foot`).toBeLessThanOrEqual(m.foot[0] + 1)
        expect(m.foot[1], `${where}: buttons in the window`).toBeLessThanOrEqual(m.high)
        expect(m.room[1], `${where}: room for the figures`).toBeGreaterThan(m.high * 0.28)
        if (m.number) {
          expect(m.number[1], `${where}: the number below the figures`).toBeGreaterThanOrEqual(m.room[2] - 1)
          expect(m.number[2], `${where}: the number inside the window`).toBeLessThanOrEqual(m.wide)
        }
        await page.keyboard.press('ArrowRight')
      }
      expect(errors).toEqual([])
    }, 120_000)
  }

  it('makes the picture, with and without names', async () => {
    const years = { 1: lookBackSample({ agents: 1 }), 12: lookBackSample(), pages: lookBackSample({ pages: 5 }), 'pages-five': lookBackSample({ agents: 5, pages: 1240 }), 60: lookBackSample({ agents: 60 }), member: lookBackSample({ member: true }), 'member-60': lookBackSample({ agents: 60, member: true }), small: lookBackSample({ agents: 2, member: true, quiet: true }) }
    for (const [what, raw] of Object.entries(years)) {
      await page.evaluate((raw) => (window as never as { play: (...a: unknown[]) => Promise<unknown> }).play(raw, false, true), raw)
      for (const names of [false, true]) {
        for (const [form, size] of [['tall', [1080, 1860]], ['wide', [1920, 1080]]] as const) {
          const url = await page.evaluate(([n, f]) => (window as never as { savePicture: (n: boolean, f: string) => Promise<string> }).savePicture(n, f), [names, form] as const)
          const png = Buffer.from(url.split(',')[1], 'base64')
          expect([png.readUInt32BE(16), png.readUInt32BE(20)]).toEqual(size)
          if (SHOTS) (await import('node:fs')).writeFileSync(`${SHOTS}/picture-${what}-${form}${names ? '-names' : ''}.png`, png)
        }
      }
    }
  }, 60_000)
})
