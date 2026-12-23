// A message in a Thread (or a Home chat) never gets wider than its share of the pane, whatever is in it, and a short one
// is as wide as its words (see thread-width.config.ts).
import { expect, test, type Page } from '@playwright/test'
import * as fs from 'fs'
import * as path from 'path'
import type { Case } from './thread-width.fixture'
import { FREEZE_CSS, installTauriShim } from './mock-daemon'

const FIXTURE = `/@fs${path.join(__dirname, 'thread-width.fixture.tsx')}`
/** Your bubble's tail stands this far out of its box (px). */
const TAIL = 6
const SHOTS = process.env.THREAD_WIDTH_SHOTS

const LINE = 'Shall we send the new price list to every customer on Friday, or first to the ten who asked for it? '.repeat(4).trim()
const SOLID = 'x'.repeat(400)
const answer = (quote: string, words: string): string => `↩ #7 sales:\n${quote.split('\n').map((l) => (l ? `> ${l}` : '>')).join('\n')}\n\n${words}`
/** A card's question: paragraphs. */
const QUESTION = `${LINE}\n\nThe ten have asked twice.\n\n${LINE}`
const WIDE_IMAGE = 'https://pictures.example/wide.svg'
const CODE = `\`\`\`\n${'cargo build --release '.repeat(20)}\n${SOLID}\n\`\`\``
const TABLE = `| ${'Column name | '.repeat(14)}\n|${'---|'.repeat(14)}\n| ${'averylongvalue | '.repeat(14)}`
const WORDS = 'First to the ten who asked. Then we see what they say, change what has to change, and send it to everyone else the week after.'

/** Several long paragraphs and a list: taller than the fold. */
const LARGE = [WORDS.repeat(3), WORDS.repeat(2), `- ${WORDS}\n- Prices first\n- ${WORDS} ${WORDS}\n- Then the terms`, WORDS.repeat(3), WORDS.repeat(2), WORDS.repeat(3)].join('\n\n')

const both = (id: string, c: Omit<Case, 'id' | 'mine'>): Case[] => [
  { id: `${id}-mine`, mine: true, ...c },
  { id: `${id}-theirs`, mine: false, ...c },
]
/** Drawn (and pictured) together. */
const REPLIES: Case[] = [
  ...both('reply', { body: answer(LINE, WORDS) }),
  ...both('reply-short', { body: answer(LINE, 'ok') }),
  ...both('reply-solid', { body: answer(SOLID, 'ok') }),
]
const LARGE_REPLIES: Case[] = [
  ...both('large-to-short', { body: answer('Which ones?', LARGE) }),
  ...both('large-to-line', { body: answer(LINE, LARGE) }),
  ...both('large-to-question', { body: answer(QUESTION, LARGE) }),
  ...both('large-home', { body: LARGE, homeReply: LINE }),
]
const HOME: Case[] = [...both('home', { body: 'ok', homeReply: LINE }), ...both('home-solid', { body: WORDS, homeReply: SOLID })]
const TEXT: Case[] = [
  ...both('word', { body: SOLID }),
  ...both('url', { body: `See https://example.com/${'path/'.repeat(80)}` }),
  ...both('code', { body: `Run this:\n\n${CODE}` }),
]
const BOXES: Case[] = [
  ...both('table', { body: TABLE }),
  ...both('image', { body: `Look:\n\n![wide](${WIDE_IMAGE})` }),
  ...both('file', { body: 'Here it is.', file: `${'long-file-name-'.repeat(20)}.zip` }),
  ...both('name', { body: 'ok', author: 'a-sender-with-a-very-long-name-'.repeat(8) }),
]
/** One of each, in one picture. */
const MIXED = `The build, its sizes and the front:\n\n\`\`\`\n${'cargo build --release --locked '.repeat(4)}\n\`\`\`\n\n${TABLE}\n\n![wide](${WIDE_IMAGE})`
const DESIGN: Case[] = [
  { id: 'long-mine', mine: true, body: answer(QUESTION, LARGE) },
  { id: 'long-theirs', mine: false, body: answer(QUESTION, LARGE) },
  { id: 'ok-mine', mine: true, body: answer(LINE, 'ok') },
  { id: 'mixed-mine', mine: true, body: answer(LINE, MIXED) },
  { id: 'mixed-theirs', mine: false, body: answer(LINE, MIXED) },
]
const SHORT = both('short', { body: 'ok' })

const LOOKS = {
  'glass-dark': { style: 'glass', palette: 'obsidian', scheme: 'dark' },
  'glass-light': { style: 'glass', palette: 'veil', scheme: 'light' },
  'terminal-dark': { style: 'terminal', palette: 'charcoal', scheme: 'dark' },
  'terminal-light': { style: 'terminal', palette: 'paper', scheme: 'light' },
} as const
type Look = keyof typeof LOOKS

async function boot(page: Page, look: Look): Promise<void> {
  const { style, palette, scheme } = LOOKS[look]
  await page.setViewportSize({ width: 1440, height: 1700 })
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' })
  await page.addInitScript((keys) => {
    for (const [k, v] of Object.entries(keys)) localStorage.setItem(k, v)
  }, { 'k2.style': style, 'k2.palette': palette, [`k2.palette.${scheme}`]: palette, 'k2.scheme': scheme, 'k2.style.migrated': '1', 'k2.style.migrated-0-46-11-glass': '1' })
  await installTauriShim(page)
  await page.route(WIDE_IMAGE, (r) =>
    r.fulfill({ contentType: 'image/svg+xml', body: '<svg xmlns="http://www.w3.org/2000/svg" width="3000" height="300"><rect width="3000" height="300" fill="teal"/></svg>' }),
  )
  await page.goto('/', { waitUntil: 'domcontentloaded' })
  await page.addStyleTag({ content: FREEZE_CSS })
  await expect(page.locator('#root > *').first()).toBeAttached({ timeout: 40_000 })
  expect(await page.evaluate(() => ({ ...document.documentElement.dataset }))).toMatchObject({ style, palette, scheme })
}

interface Measured {
  id: string
  mine: boolean
  /** Its row's outermost edges (the name, the bubble, a file, the status line) and its widest box. */
  left: number
  right: number
  widest: number
  /** The bubble. */
  width: number
  quote: { lines: number; title: string; text: string } | null
  /** How far its content runs past its right edge (px). */
  spill: number
}

async function draw(page: Page, width: number, cases: Case[], shot: string): Promise<{ list: { left: number; right: number; share: number; client: number; scroll: number }; rows: Measured[] }> {
  await page.evaluate(async ([f, w, cs]) => (await import(/* @vite-ignore */ f as string)).show(w, cs), [FIXTURE, width, cases] as const)
  await expect(page.locator('#width-pane [data-zen-bubble]')).toHaveCount(cases.length)
  // Fonts, the column's own measuring, the quote's fit and a lazily drawn code block.
  await page.evaluate(() => document.fonts.ready)
  await page.waitForTimeout(600)
  if (SHOTS) {
    fs.mkdirSync(SHOTS, { recursive: true })
    await page.locator('#width-pane').screenshot({ path: path.join(SHOTS, `${shot}.png`) })
  }
  return page.evaluate(() => {
    const list = document.querySelector<HTMLElement>('#width-pane [data-list]')!
    const l = list.getBoundingClientRect()
    const rows = [...list.querySelectorAll<HTMLElement>('[data-zen-bubble]')].map((b) => {
      const r = b.getBoundingClientRect()
      const boxes = [...b.closest('[data-zen-message]')!.children].map((e) => e.getBoundingClientRect()).filter((e) => e.width > 0)
      const q = b.querySelector<HTMLElement>('[data-thread-reply-quote]')
      const t = q?.querySelector<HTMLElement>('[data-reply-quote-text]')
      return {
        id: b.closest<HTMLElement>('[data-zen-message]')!.dataset.zenMessage!,
        mine: b.dataset.zenBubble === 'me',
        left: Math.min(...boxes.map((e) => e.left)),
        right: Math.max(...boxes.map((e) => e.right)),
        widest: Math.max(...boxes.map((e) => e.width)),
        width: r.width,
        quote: q && t ? { lines: q.getBoundingClientRect().height / parseFloat(getComputedStyle(t).lineHeight), title: q.title, text: t.textContent ?? '' } : null,
        spill: b.scrollWidth - b.clientWidth,
      }
    })
    return { list: { left: l.left, right: l.right, share: list.querySelector('[data-share]')!.getBoundingClientRect().width, client: list.clientWidth, scroll: list.scrollWidth }, rows }
  })
}

for (const look of Object.keys(LOOKS) as Look[])
  for (const width of [700, 320])
    test(`guard: ${look}, a ${width} px pane: no message is wider than its share of it`, async ({ page }, info) => {
      await boot(page, look)
      const wrong: string[] = []
      for (const [set, cases] of Object.entries({ replies: REPLIES, large: LARGE_REPLIES, design: DESIGN, home: HOME, text: TEXT, boxes: BOXES })) {
        const { list, rows } = await draw(page, width, cases, `${info.project.name}-${look}-${width}-${set}`)
        if (list.scroll > list.client) wrong.push(`${set}: the list scrolls sideways, ${list.scroll} in ${list.client}`)
        for (const r of rows) {
          if (r.left < list.left - 0.5 || r.right > list.right + 0.5) wrong.push(`${r.id}: out of the pane, ${r.left}–${r.right} in ${list.left}–${list.right}`)
          if (r.widest > list.share + 1) wrong.push(`${r.id}: ${Math.round(r.widest)} px wide, its share is ${Math.round(list.share)}`)
          if (r.spill > TAIL) wrong.push(`${r.id}: its content runs ${r.spill} px out of the bubble`)
          if (set === 'text' || set === 'boxes') continue
          if (!r.quote) wrong.push(`${r.id}: no quote`)
          else {
            if (!(r.quote.lines <= 2)) wrong.push(`${r.id}: the quote is ${r.quote.lines} lines`)
            if (r.id.includes('to-short') ? r.quote.text !== 'Which ones?' : !r.quote.text.endsWith('…')) wrong.push(`${r.id}: the quote reads ${r.quote.text.slice(0, 40)}`)
          }
        }
      }
      // Inside the bubble a table scrolls in its own box and a picture keeps its shape (the last set drawn: the boxes).
      const inside = await page.evaluate(() => ({
        tables: [...document.querySelectorAll<HTMLElement>('#width-pane .chat-md-table-wrap')].map((t) => t.scrollWidth > t.clientWidth && getComputedStyle(t).overflowX === 'auto'),
        pictures: [...document.querySelectorAll<HTMLImageElement>('#width-pane .markdown-content img')].map((i) => Math.round(i.clientWidth / i.clientHeight)),
      }))
      expect(inside).toEqual({ tables: [true, true], pictures: [10, 10] })
      expect(wrong).toEqual([])
    })

test('guard: a short message is as wide as its words, on its sender’s side', async ({ page }, info) => {
  await boot(page, 'glass-dark')
  for (const width of [700, 320]) {
    const { list, rows } = await draw(page, width, SHORT, `${info.project.name}-glass-dark-${width}-short`)
    for (const r of rows) {
      expect(r.width, `${r.id} in ${width}`).toBeLessThan(70)
      if (r.mine) expect(list.right - r.right, r.id).toBeLessThan(30)
      else expect(r.left - list.left, r.id).toBeLessThan(30)
    }
  }
})
