// The floating Sessions pane over a swap, frame by frame, in full Chromium:
// two sidecars' bodies in the Chat tab's column (one shown, the other
// display:none, as TabBodies keeps them), each with its header and the live
// Thread column (ThreadOverlayColumn: the empty start that centres an empty
// Thread's message box, the box's dock), and the dock's live measure. Every
// animation frame after the swap records the pane's top, the message box's
// top and the empty start's, so a frame that jumps shows; and the pane never
// covers the message box (a tall one too), in a wide window, in the smallest
// one it still floats in, and in Desktop mode's Chat window.
//
//   bun run test:chromium   (npx playwright install chromium first)
//
// CHROMIUM_PATH runs it in another build of Chrome.

import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, resolve } from 'node:path'
import { build, type Plugin } from 'esbuild'
import { chromium, type Browser, type Page } from 'playwright'
import { compile } from 'tailwindcss'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'

const require = createRequire(import.meta.url)
const here = resolve(__dirname)
const renderer = resolve(__dirname, '../..')

/** What the Thread column reads from the app, held still. The column, its
 *  empty start's placing, the box's dock and the Sessions dock's measure are
 *  the real ones; the list is a stand-in that says how full it is (before
 *  paint, as the real list does) and draws that many messages. */
const STUBS: Record<string, string> = {
  './ThreadOverlayPane': `
    import { createElement as h, memo, useLayoutEffect } from 'react'
    export const ThreadOverlayPane = memo(function ThreadOverlayPane({ addr, onFill, bottomInset }) {
      const n = window.__messages?.[addr] ?? 0
      useLayoutEffect(() => { onFill?.(n > 0 ? 'some' : 'empty') }, [n, onFill])
      return h('div', { 'data-list': '', style: { flex: '1', minHeight: '0', overflow: 'auto', display: 'flex', flexDirection: 'column', justifyContent: 'flex-end', paddingBottom: bottomInset + 'px' } },
        Array.from({ length: n }, (_, i) => h('div', { key: i, 'data-message': i, style: { height: '56px', margin: '8px auto', width: '600px', flex: 'none' } }, 'message ' + i)))
    })
    export function threadZenScopeProps() { return { 'data-k2-thread-zen': '', style: {} } }
  `,
  './ThreadViewIdentity': `import { createElement as h } from 'react'; export const ThreadViewPicture = () => h('div', { style: { width: '64px', height: '64px', margin: '0 auto' } })`,
  './LeadEmptyIntro': `export const LeadEmptyIntro = () => null`,
  './threadComposeExtras': `export const useThreadComposeExtras = () => null`,
  '@/components/Room/RoomContext': `export const useRoom = () => ({ scope: { id: 'local' } }); export const useOptionalRoom = () => null`,
  '@/lib/tip': `export const useTip = () => (t) => t ?? undefined`,
  '@/stores/settings': `export const useSettingsStore = (sel) => sel({ editor: { fontSize: 13 } })`,
  '@/hooks/useReducedMotion': `export const useReducedMotion = () => false`,
  '@/components/ui': `export const ProgressiveHeaderBlur = () => null`,
  '@/components/common/SelectableText': `import { createElement as h } from 'react'; export const SelectableRegion = ({ className, children }) => h('div', { className }, children)`,
  '@/lib/workspace-switch-focus': `export const focusThreadComposeSlotTextarea = () => false; export const switchedChatShown = () => {}`,
  '@/components/Thread/ThreadZenKit': `
    export const FOOTER_FADE_PX = 6
    export const FOOTER_FADE_TARGETS = ['[data-zen-compose-box]']
    export const ThreadFooterFade = () => null
    export function threadFadeTop(slotTop, tops) { return tops.length ? Math.round(Math.min(...tops) - slotTop - 6) : null }
  `,
  '@/components/Thread/ThreadJumpPill': `import { createContext } from 'react'; export const ThreadDockContext = createContext(null); export const THREAD_DOCK_EASE_VAR = '--k2-dock-ease'; export const THREAD_JUMP_PILL_GAP = 8`,
  '@/components/Zen/widgets/ZenActivityDrawer': `export const ZEN_DRAWER_EASE_IN = 'ease-in'; export const ZEN_DRAWER_EASE_OUT = 'ease-out'; export const ZEN_DRAWER_MS = 200`,
  '@/components/Thread/threadDropZone': `
    import { createContext } from 'react'
    export const ThreadComposeDropContext = createContext(null)
    export const ThreadDropOverlay = () => null
    export const useThreadComposeDropSlot = () => ({ handler: null, slot: {} })
    export const useThreadDropZone = () => ({ over: false, handlers: {} })
  `,
}

const appPaths: Plugin = {
  name: 'sessions-pane-swap-page',
  setup(b) {
    b.onResolve({ filter: /.*/ }, (args) => (args.path in STUBS ? { path: args.path, namespace: 'stub' } : undefined))
    b.onLoad({ filter: /.*/, namespace: 'stub' }, (args) => ({ contents: STUBS[args.path], loader: 'js', resolveDir: here }))
    b.onResolve({ filter: /^@\// }, (args) => b.resolve(`./${args.path.slice(2)}`, { resolveDir: renderer, kind: args.kind }))
  },
}

async function bundle(): Promise<string> {
  const entry = `
    import { createElement as h, useRef, useState } from 'react'
    import { createRoot } from 'react-dom/client'
    import { flushSync } from 'react-dom'
    import { ThreadOverlayColumn } from '@/components/SessionView/ThreadOverlayColumn'
    import { useSessionsPanePlace } from './useSessionsPanePlace'
    // The message bar, as tall as its draft.
    const bar = (id) => h('div', { 'data-zen-compose-box': '', style: { height: (window.__bars?.[id] ?? 56) + 'px', margin: '0 12px 12px' } }, h('textarea', { style: { width: '100%', height: '100%' } }))
    function Body({ id, shown }) {
      return h('div', { 'data-tab-id': id, style: { position: 'absolute', inset: '0', display: shown ? 'flex' : 'none', flexDirection: 'column' } },
        h('div', { 'data-session-header': '', 'data-header': id, style: { height: '44px', flex: 'none', display: 'flex', alignItems: 'center', justifyContent: 'space-between', padding: '0 12px' } },
          h('span', null, id), h('div', null, h('button', { type: 'button', style: { height: '28px' } }, 'Back'))),
        h('div', { style: { position: 'relative', flex: '1', minHeight: '0', display: 'flex' } },
          h(ThreadOverlayColumn, { addr: id, conversationId: id, active: shown, composeBar: bar(id), centreEmpty: true, textCapPx: 720, agentName: id })))
    }
    // The dock as SessionsDock draws it: a layer over the column, beside the
    // bodies, and the pane where useSessionsPanePlace puts it.
    function Dock({ bodyTabId }) {
      const host = useRef(null)
      const pane = useRef(null)
      const p = useSessionsPanePlace(host, pane, bodyTabId, false)
      return h('div', { ref: host, className: 'pointer-events-none absolute inset-0', style: { zIndex: 5 }, 'data-sessions-dock': '' },
        p.mode === 'pane' ? h('aside', { ref: pane, 'data-sessions-pane': '', style: { top: p.top, right: 12, width: p.width, maxHeight: p.maxHeight } }, h('div', { style: { height: '240px' } }, 'Sessions')) : null)
    }
    let show = () => {}
    function Column({ ids }) {
      const [shown, setShown] = useState(ids[0])
      show = setShown
      return h('div', { 'data-column': '', style: { position: 'relative', height: '100%', overflow: 'hidden' } },
        ids.map((id) => h(Body, { key: id, id, shown: id === shown })),
        h(Dock, { bodyTabId: shown }))
    }
    // Desktop mode's Chat window: the same column in a window's frame on the
    // desktop (DesktopChatBody: the bodies and the dock in one box).
    const Window = ({ ids }) => h('div', { 'data-desktop-window': 'chat', style: { position: 'absolute', left: '90px', top: '70px', width: '1260px', height: '740px', overflow: 'hidden', borderRadius: '12px' } },
      h('div', { style: { height: '32px' } }), h('div', { 'data-desktop-chat-body': '', style: { position: 'absolute', top: '32px', left: '0', right: '0', bottom: '0' } }, h(Column, { ids })))
    window.k = {
      mount(messages, bars, desktop) {
        window.__messages = messages
        window.__bars = bars
        flushSync(() => createRoot(document.getElementById('root')).render(h(desktop ? Window : Column, { ids: Object.keys(messages) })))
      },
      // A pick in the pane (a press: React renders it at once), then every
      // animation frame for a while.
      async swap(to, frames) {
        const seen = []
        const read = () => {
          const q = (s) => document.querySelector(s)
          const body = q('[data-tab-id="' + to + '"]')
          const box = body?.querySelector('[data-testid="agent-session-thread-compose-box"]')
          const start = body?.querySelector('[data-thread-empty-start]')
          const first = body?.querySelector('[data-message]')
          const r = (el) => { if (!el) return null; const b = el.getBoundingClientRect(); return { left: b.left, top: b.top, right: b.right, bottom: b.bottom } }
          const pane = r(q('[data-sessions-pane]'))
          seen.push({
            pane: pane?.top ?? null,
            paneBox: pane,
            boxBox: r(box),
            column: r(q('[data-column]')),
            box: box ? Math.round(box.getBoundingClientRect().top) : null,
            start: start && getComputedStyle(start).visibility !== 'hidden' ? Math.round(start.getBoundingClientRect().top) : null,
            first: first ? Math.round(first.getBoundingClientRect().top) : null,
          })
        }
        // What each frame paints: read after the frame's layout and every
        // ResizeObserver the page had (a new observer, made in the frame's
        // own animation callback, is told last), so what the Thread's and the
        // dock's observers change in that frame is in it.
        const sentinel = document.body.appendChild(document.createElement('div'))
        const painted = () => new Promise((r) => requestAnimationFrame(() => {
          const ro = new ResizeObserver(() => { ro.disconnect(); read(); r() })
          ro.observe(sentinel)
        }))
        await new Promise((r) => requestAnimationFrame(() => { flushSync(() => show(to)); r() }))
        seen.length = 0
        for (let i = 0; i < frames; i++) await painted()
        sentinel.remove()
        return seen
      },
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
    define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env': JSON.stringify({ DEV: false, PROD: true, MODE: 'production' }) },
    plugins: [appPaths],
  })
  return out.outputFiles[0].text
}

async function appCss(): Promise<string> {
  const compiler = await compile(readFileSync(resolve(renderer, 'globals.css'), 'utf8'), {
    base: renderer,
    loadStylesheet: async (id: string, base: string) => {
      const path = id === 'tailwindcss' ? require.resolve('tailwindcss/index.css') : resolve(base, id)
      return { path, base: dirname(path), content: readFileSync(path, 'utf8') }
    },
  })
  const classes = ['relative', 'absolute', 'inset-0', 'left-0', 'right-0', 'bottom-0', 'flex', 'flex-col', 'flex-1', 'min-w-0', 'min-h-0', 'overflow-hidden', 'h-full', 'pointer-events-none', 'pointer-events-auto']
  return compiler.build(classes).replace(/@font-face\s*\{[^}]*\}/g, '') + readFileSync(resolve(here, 'sessions-pane.css'), 'utf8')
}

type Box = { left: number; top: number; right: number; bottom: number }
type Frame = { pane: number | null; paneBox: Box | null; boxBox: Box | null; column: Box | null; box: number | null; start: number | null; first: number | null }

const overlaps = (a: Box, b: Box): boolean => a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
const inside = (a: Box, b: Box): boolean => a.left >= b.left && a.right <= b.right && a.top >= b.top && a.bottom <= b.bottom

describe('the floating Sessions pane holds still over a swap', () => {
  let browser: Browser
  let script: string
  let css: string
  beforeAll(async () => {
    const exe = process.env.CHROMIUM_PATH
    browser = await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }), args: ['--window-size=1400,900', '--hide-scrollbars'] })
    ;[script, css] = await Promise.all([bundle(), appCss()])
  }, 120_000)
  afterAll(async () => browser?.close())

  interface Where { bars?: Record<string, number>; viewport?: { width: number; height: number }; desktop?: boolean }
  async function open(messages: Record<string, number>, where: Where = {}): Promise<{ page: Page; errors: string[] }> {
    const page = await (await browser.newContext({ viewport: where.viewport ?? { width: 1400, height: 900 } })).newPage()
    const errors: string[] = []
    page.on('pageerror', (e) => errors.push(String(e)))
    await page.setContent(`<!doctype html><html data-style="glass"><head><style>html,body,#root{height:100%;margin:0} ${css}</style></head><body><div id="root"></div></body></html>`)
    await page.addScriptTag({ content: script })
    expect(errors).toEqual([])
    await page.evaluate(
      ([m, b, d]) => (window as unknown as { k: { mount: (m: Record<string, number>, b: Record<string, number>, d: boolean) => void } }).k.mount(m, b, d),
      [messages, where.bars ?? {}, where.desktop === true] as const,
    )
    await page.waitForTimeout(600)
    return { page, errors }
  }
  const swap = (page: Page, to: string): Promise<Frame[]> =>
    page.evaluate((t) => (window as unknown as { k: { swap: (t: string, n: number) => Promise<Frame[]> } }).k.swap(t, 40), to)

  // About the smallest window the pane still floats in: the message box's
  // cap (720px of text and the 12px gaps, 744) and the pane's room on each
  // side (2 x 244) is 1232; and short.
  const SMALL = { width: 1240, height: 480 }
  const CASES: [string, Record<string, number>, Where?][] = [
    ['empty to empty', { a: 0, b: 0 }],
    ['full to full', { a: 12, b: 12 }],
    ['empty to full', { a: 0, b: 12 }],
    ['full to empty', { a: 12, b: 0 }],
    ['full to full, one with a long draft', { a: 12, b: 12 }, { bars: { b: 140 } }],
    ['a tall message box (lines typed, files attached) and an empty Thread', { a: 12, b: 0 }, { bars: { a: 320, b: 320 } }],
    ['the smallest window the pane floats in', { a: 12, b: 0 }, { viewport: SMALL, bars: { a: 200 } }],
    ['Desktop mode’s Chat window', { a: 12, b: 0 }, { desktop: true, bars: { a: 200 } }],
  ]
  for (const [name, messages, where] of CASES)
    it(`guard: ${name}: the pane's top never moves, in any frame, there and back, and it never covers the message box`, async () => {
      const { page, errors } = await open(messages, where)
      const before = await page.evaluate(() => document.querySelector('[data-sessions-pane]')?.getBoundingClientRect().top ?? null)
      expect(before, 'the pane floats').not.toBeNull()
      const there = await swap(page, 'b')
      const back = await swap(page, 'a')
      expect(errors).toEqual([])
      for (const [i, f] of [...there, ...back].entries()) {
        const at = `frame ${i}: ${JSON.stringify(f)} (before ${before}); there ${JSON.stringify(there.slice(0, 3))}`
        expect(Math.abs((f.pane ?? NaN) - before!), at).toBeLessThanOrEqual(0.5)
        expect(f.paneBox && f.boxBox && f.column, at).toBeTruthy()
        expect(overlaps(f.paneBox!, f.boxBox!), at).toBe(false)
        expect(inside(f.paneBox!, f.column!), at).toBe(true)
      }
      await page.close()
    })
})
