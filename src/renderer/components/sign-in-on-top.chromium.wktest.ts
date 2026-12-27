// The sign-in screen over an open dialog, in a real browser: jsdom has neither
// layers nor a Tab order. The real <RemoteSignIn>, dialogs of the app's own
// layer (above the screen's) and the app's stylesheet.
// Only the server is a stand-in.
//
//   bun run test:chromium -- sign-in-on-top
//
// CHROMIUM_PATH runs it in another build of Chrome.

import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, resolve } from 'node:path'
import { build } from 'esbuild'
import { chromium, type Browser, type Page } from 'playwright'
import { compile } from 'tailwindcss'
import { afterAll, beforeAll, beforeEach, expect, it } from 'vitest'

const require = createRequire(import.meta.url)
const renderer = resolve(__dirname, '..')

const APP = `
import '@/lib/key-door'
import React, { useState } from 'react'
import { createRoot } from 'react-dom/client'
import { flushSync } from 'react-dom'
import { AccessSheet } from '@/components/Settings/sections/AccessDialogs'
import { RemoteSignIn } from '@/components/RemoteSignIn'
import { useConnectHostStore } from '@/stores/connect-host'
import ConfirmDialog from '@/components/ConfirmDialog/ConfirmDialog'
import ContextMenu from '@/components/ContextMenu/ContextMenu'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { useContextMenuStore } from '@/stores/context-menu'

const B = { id: 'b', label: 'Garden', hostname: 'garden.test', port: 443, secure: true, username: 'anna', token: 'tok-anna', remember: false, lastConnectedAt: null }
useConnectHostStore.setState({ hosts: [B], activeHost: B, connectionStatus: 'connected', recovery: { kind: 'connected' }, restrictedHosts: [] })

function App() {
  const [open, setOpen] = useState('')
  const pending = useConnectHostStore((s) => s.pendingSignIn)
  window.said = window.said ?? []
  window.t = {
    menu: () => void useContextMenuStore.getState().show(200, 200, [{ id: 'delete', label: 'Delete' }]).then((x) => window.said.push('menu ' + x)),
    ask: (over) => void useConfirmDialogStore.getState().confirm({ title: 'Go on?', message: '', confirmLabel: 'Yes', destructive: true, asked: true, overSignIn: over === 'over' }).then((x) => window.said.push('ask ' + x)),
    open: (n) => flushSync(() => setOpen(n)),
    signIn: () => flushSync(() => useConnectHostStore.setState({ pendingSignIn: { ...B, token: '' } })),
    back: () => flushSync(() => useConnectHostStore.getState().cancelSignIn()),
  }
  return <>
    <main><button id="behind">Behind</button></main>
    {open === 'sheet' ? <AccessSheet title="A form" onClose={() => setOpen('')} testId="dialog" footer={<button id="save">Save</button>}><input id="text" /><input id="secret" type="password" /></AccessSheet> : null}
    <ContextMenu />
    <ConfirmDialog />
    {pending ? <RemoteSignIn key={pending.id} host={pending} swap /> : null}
  </>
}
createRoot(document.getElementById('root')).render(<App />)
`

let browser: Browser
let page: Page
let script = ''
let css = ''

beforeAll(async () => {
  const out = await build({
    stdin: { contents: APP, loader: 'tsx', resolveDir: renderer },
    bundle: true,
    write: false,
    format: 'iife',
    outfile: 'out.js',
    jsx: 'automatic',
    alias: { '@': renderer, '@shared': resolve(renderer, '../shared'), '@k2/activity': resolve(renderer, '../../sdk/activity/src/core.ts') },
    define: { 'process.env.NODE_ENV': '"development"', 'import.meta.env': '{"DEV":false,"MODE":"test"}', 'import.meta.url': '"http://garden.page/"' },
    loader: { '.svg': 'dataurl', '.png': 'dataurl', '.ttf': 'empty', '.woff2': 'empty', '.css': 'empty', '.wasm': 'empty', '.mp3': 'empty', '.wav': 'empty' },
    logLevel: 'silent',
  })
  script = out.outputFiles.find((f) => f.path.endsWith('.js'))!.text
  const compiler = await compile(readFileSync(resolve(renderer, 'globals.css'), 'utf8'), {
    base: renderer,
    loadStylesheet: async (id: string, base: string) => {
      const path = id === 'tailwindcss' ? require.resolve('tailwindcss/index.css') : resolve(base, id)
      return { path, base: dirname(path), content: readFileSync(path, 'utf8') }
    },
  })
  const used = ['components/RemoteSignIn.tsx', 'components/Settings/sections/AccessDialogs.tsx', 'components/ui/Dialog.tsx'].map((f) => readFileSync(resolve(renderer, f), 'utf8')).join(' ')
  css = compiler.build([...new Set(used.split(/[\s"'`{}]+/))]).replace(/@font-face\s*\{[^}]*\}/g, '')
  const exe = process.env.CHROMIUM_PATH
  browser = await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }) })
}, 240_000)
afterAll(async () => browser?.close())

beforeEach(async () => {
  await page?.close()
  page = await browser.newPage()
  await page.addInitScript(() => {
    ;(window as never as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = { invoke: async () => null, transformCallback: () => 0, metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } } }
  })
  await page.route('**/*', async (r) => {
    const u = new URL(r.request().url())
    if (u.hostname === 'garden.page') return r.fulfill({ contentType: 'text/html', body: `<!doctype html><html data-style="glass" data-scheme="dark"><head><style>${css}</style></head><body><div id="root"></div></body></html>` })
    const headers = { 'access-control-allow-origin': '*', 'access-control-allow-headers': '*' }
    if (r.request().method() === 'OPTIONS') return r.fulfill({ status: 204, headers })
    return r.fulfill({ headers, json: {} })
  })
  await page.goto('http://garden.page/')
  await page.addScriptTag({ content: script })
  await page.locator('#behind').waitFor()
})

const t = (name: string, arg?: string): Promise<void> => page.evaluate(([n, a]) => (window as never as { t: Record<string, (x?: string) => void> }).t[n!](a), [name, arg] as const)
const settled = (): Promise<void> => page.evaluate(() => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))))
const SCREEN = '[role="dialog"][aria-label="Sign in to Garden"]'
const inScreen = (): Promise<boolean> => page.evaluate((s) => !!document.activeElement?.closest(s), SCREEN)
/** Whose the point in the middle of `box` is, and how much of the dialog shows. */
const seen = (box: { x: number; y: number; width: number; height: number }): Promise<{ screen: boolean; dialog: boolean; opacity: string }> =>
  page.evaluate(([s, x, y]) => {
    const el = document.elementFromPoint(x as number, y as number)
    let opacity = '1'
    for (let at = document.querySelector('#text') as Element | null; at; at = at.parentElement) if (getComputedStyle(at).opacity === '0') opacity = '0'
    return { screen: !!el?.closest(s as string), dialog: !!el?.closest('[data-testid="dialog"]'), opacity }
  }, [SCREEN, box.x + box.width / 2, box.y + box.height / 2] as const)

async function form(): Promise<{ x: number; y: number; width: number; height: number }> {
  await t('open', 'sheet')
  await page.locator('#text').fill('some words')
  await page.locator('#secret').fill('pw-1')
  return (await page.getByTestId('dialog').boundingBox())!
}

it('guard: the dialog can’t be seen or pressed while the screen stands; it is there again afterwards, its password field empty', async () => {
  const box = await form()
  expect(await seen(box)).toEqual({ screen: false, dialog: true, opacity: '1' })
  await t('signIn')
  await page.locator(SCREEN).waitFor()
  await settled()
  expect(await seen(box)).toEqual({ screen: true, dialog: false, opacity: '0' })
  await t('back')
  await page.locator(SCREEN).waitFor({ state: 'detached' })
  await settled()
  expect(await seen(box)).toEqual({ screen: false, dialog: true, opacity: '1' })
  expect([await page.locator('#text').inputValue(), await page.locator('#secret').inputValue()]).toEqual(['some words', ''])
  expect(await page.evaluate(() => document.activeElement?.id)).toBe('secret')
})

it('guard: Tab and Shift+Tab stay on the screen, typing lands there, and Escape does nothing to the dialog', async () => {
  await form()
  await t('signIn')
  await page.waitForFunction((s) => !!document.activeElement?.closest(s), SCREEN)
  await page.keyboard.type('typed')
  for (const key of ['Tab', 'Shift+Tab'])
    for (let i = 0; i < 20; i++) {
      await page.keyboard.press(key)
      expect(await inScreen()).toBe(true)
    }
  await page.keyboard.press('Escape')
  await settled()
  expect(await page.getByTestId('dialog').count()).toBe(1)
  expect([await page.locator('#text').inputValue(), await page.locator('#secret').inputValue()]).toEqual(['some words', ''])
})

const said = (): Promise<string[]> => page.evaluate(() => (window as never as { said: string[] }).said)
const cursorOnScreen = (): Promise<unknown> => page.waitForFunction((s) => document.activeElement?.closest(s) && document.activeElement.tagName === 'INPUT', SCREEN)

it('guard: a menu and a question open under it answer to no key; every letter lands in the password field', async () => {
  await t('menu')
  await t('ask')
  await t('signIn')
  await cursorOnScreen()
  await page.keyboard.type('abc')
  await page.keyboard.press('ArrowDown')
  await page.keyboard.press('Enter')
  await page.mouse.click(5, 400)
  await page.keyboard.press('Enter')
  await settled()
  // The press beside the menu puts it away, as anywhere; nothing is picked or answered.
  expect(await said()).toEqual(['menu null'])
  expect(await page.locator(`${SCREEN} input[type="password"]`).inputValue()).toBe('abc')
})

it('guard: the server menu on it has its own keys: arrows, Enter, Escape; it offers nothing that opens under it', async () => {
  await t('signIn')
  await cursorOnScreen()
  const menu = page.locator(`${SCREEN} [role="listbox"][aria-label="Servers"]`)
  const button = page.locator(`${SCREEN} button`, { hasText: 'Garden' }).first()
  await button.click()
  await menu.waitFor()
  expect(await page.locator(SCREEN).getByText('Add a server…').count()).toBe(0)
  const lit = (): Promise<string | null> => page.locator(`${SCREEN} input[aria-label="Search servers"]`).getAttribute('aria-activedescendant')
  const first = await lit()
  await page.keyboard.press('ArrowDown')
  expect(await lit()).not.toBe(first)
  await page.keyboard.press('Escape')
  await menu.waitFor({ state: 'detached' })
  expect(await page.locator(SCREEN).count()).toBe(1)
})

it('guard: the question about quitting is on it: seen, pressed, and answered by Escape', async () => {
  await t('signIn')
  await cursorOnScreen()
  await t('ask', 'over')
  const yes = page.getByRole('button', { name: 'Yes' })
  const box = (await yes.boundingBox())!
  expect(await page.evaluate(([x, y]) => document.elementFromPoint(x!, y!)?.textContent, [box.x + box.width / 2, box.y + box.height / 2])).toBe('Yes')
  await yes.click()
  await t('ask', 'over')
  await yes.waitFor()
  for (let i = 0; i < 6; i++) {
    await page.keyboard.press('Tab')
    expect(await page.evaluate(() => !!document.activeElement?.closest('[data-dialog-box]')?.querySelector('[data-confirm-dialog]'))).toBe(true)
  }
  await page.keyboard.press('Escape')
  await yes.waitFor({ state: 'detached' })
  expect(await said()).toEqual(['ask true', 'ask false'])
  expect(await page.locator(SCREEN).count()).toBe(1)
})
