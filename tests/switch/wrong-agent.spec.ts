// Not one key, paste or Enter may reach an agent other than the one the person sees.
//
// 200 quick switches at random, by key and by click, between kept chats and chats never opened, on this computer and on
// a far server, with typing, pasting, Enter, Tab, the command palette, the running agents' panel, Settings and other
// pages opened and closed in between, dialogs that open by themselves, other tabs, split chats, and the layer the
// chats live in taken away and put back. What is typed says which agent was on screen at that moment (a for the first,
// b for the second, z for none), so whatever reaches an agent, a message box or the daemon tells whose it was.
//
// Dictation goes on in the box it was begun in, also after a switch: what it says by then is a capital Q, which may be
// nowhere at the end.
//
// SWITCH_SEED=<n> runs one again; the seed is printed.
import { expect, test, type Page } from '@playwright/test'
import { keyOf, openApp, rowOf, serveApp } from './harness'
import { makeAgents, startStubDaemon } from './stub-daemon'

const SWITCHES = 200
const agents = makeAgents(12, [1, 2, 5, 8], [3, 7])
const letterOf = (projectId: string | null): string => (projectId ? String.fromCharCode(96 + Number(projectId.slice(1))) : 'z')

/** The same numbers for the same seed (mulberry32). */
function dice(seed: number): () => number {
  let a = seed
  return () => {
    a = (a + 0x6d2b79f5) | 0
    let t = Math.imul(a ^ (a >>> 15), 1 | a)
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
}

type W = {
  __probe: { seen(): string | null }
  __wrong: string[]
  __saying: HTMLTextAreaElement | null
  __switch: Record<'palette' | 'running' | 'settings' | 'page' | 'dialog' | 'tabs' | 'retained', { getState(): Record<string, (...a: unknown[]) => void> }>
}
const seen = (page: Page): Promise<string | null> => page.evaluate(() => (window as unknown as W).__probe.seen())
const call = (page: Page, store: keyof W['__switch'], fn: string, ...args: unknown[]): Promise<void> =>
  page.evaluate(([s, f, a]) => (window as unknown as W).__switch[s as 'page'].getState()[f as string](...(a as unknown[])), [store, fn, args] as const)

/** As the browser pastes: an event at whatever has the cursor, then, unless the app took it, the text. Not through the
 *  computer's own clipboard, which is the person's. */
const paste = (page: Page, text: string): Promise<void> => page.evaluate((t) => {
  const at = document.activeElement ?? document.body
  const data = new DataTransfer()
  data.setData('text/plain', t)
  const e = new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: data })
  if (at.dispatchEvent(e) && document.activeElement === at && /^(TEXTAREA|INPUT)$/.test(at.tagName)) document.execCommand('insertText', false, t)
}, text)

/** Dictation, as the browser sends it: no keys, straight to the box it was begun in. `begin`: in what has the cursor,
 *  saying which agent is on screen. `go on`: some more, said after a switch, and the end of it. */
const dictate = (page: Page, how: 'begin' | 'go on'): Promise<string | null> => page.evaluate((begin) => {
  const w = window as unknown as W
  const on = w.__probe.seen()
  const at = document.activeElement
  if (begin) w.__saying = at instanceof HTMLTextAreaElement && at.closest('[data-retained-chat]') ? at : null
  const box = w.__saying
  if (!box?.isConnected) return null
  // Come back to the agent it was begun at, the person sees it: theirs.
  const here = begin || box.closest<HTMLElement>('[data-retained-chat]')?.dataset.retainedChat === on
  const word = here && on ? String.fromCharCode(96 + Number(on.slice(1))) : 'Q'
  const tell = (e: Event): void => void box.dispatchEvent(e)
  const write = (inputType: string): void => {
    tell(new InputEvent('beforeinput', { bubbles: true, cancelable: false, inputType, data: word }))
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!.call(box, box.value + word)
    tell(new InputEvent('input', { bubbles: true, inputType, data: word }))
  }
  if (begin) tell(new CompositionEvent('compositionstart', { bubbles: true }))
  tell(new CompositionEvent('compositionupdate', { bubbles: true, data: word }))
  write('insertCompositionText')
  if (begin) return word
  tell(new CompositionEvent('compositionend', { bubbles: true, data: word }))
  write('insertFromComposition')
  w.__saying = null
  return word
}, how === 'begin')

for (const [where, rtt, remote] of [['this computer', 2, false], ['a server 80 ms away', 80, true]] as const)
  for (const focus of ['composer', 'terminal'] as const)
    test(`${where}, the cursor goes to the ${focus === 'composer' ? 'message box' : 'terminal'}: ${SWITCHES} quick switches, nothing lands elsewhere`, async ({ page }) => {
      const seed = Number(process.env.SWITCH_SEED) || Math.floor(Math.random() * 1e9)
      const roll = dice(seed)
      const one = <T,>(xs: readonly T[]): T => xs[Math.floor(roll() * xs.length)]
      const daemon = await startStubDaemon({ rtt, agents })
      const app = await serveApp()
      await openApp(page, app.url, daemon, { remote, storage: { 'k2.workspaceSwitchFocus': focus } })
      await page.waitForFunction(() => document.querySelector('[data-terminal-webgl-host] canvas'), undefined, { timeout: 30_000 })
      await page.waitForTimeout(1500)
      // Where the browser itself sends each key and paste: to the agent on screen, or to none.
      await page.evaluate(() => {
        const w = window as unknown as W
        w.__wrong = []
        for (const type of ['keydown', 'paste', 'beforeinput', 'input'] as const) document.addEventListener(type, (e) => {
          const chat = e.target instanceof Element ? e.target.closest<HTMLElement>('[data-retained-chat]') : null
          if (chat && (chat.hasAttribute('data-pinned-chat-parked') || chat.closest('[data-pinned-chat-hidden-host]'))) w.__wrong.push(`${type} in ${chat.dataset.retainedChat}, out of sight`)
        }, true)
      })
      const did: string[] = []
      const type = async (how: 'key' | 'paste' | 'Enter'): Promise<void> => {
        const on = await seen(page)
        did.push(`${how}@${on ?? '-'}`)
        if (how === 'key') await page.keyboard.press(letterOf(on))
        else if (how === 'paste') await paste(page, letterOf(on).repeat(3))
        else await page.keyboard.press('Enter')
      }
      for (let i = 0; i < SWITCHES; i++) {
        // Tab can leave the cursor in a search field, and a switch leaves it there: out of it now and then.
        if (i % 8 === 0) await page.evaluate(() => { const at = document.activeElement; if (at instanceof HTMLElement && !at.closest('[data-retained-chat]')) at.blur() })
        const to = one(agents.slice(0, roll() < 0.6 ? 4 : 10))
        const said = roll() < 0.2 && await dictate(page, 'begin')
        if (said) did.push(`dictating ${said}`)
        did.push(`-> ${to.projectId}`)
        const row = rowOf(page, to)
        if (roll() < 0.7) await page.keyboard.press(keyOf(to.n))
        else if (await row.isVisible() && (await seen(page))) await row.click({ timeout: 2000 }).catch(() => { did.push('(covered)') })
        if (said) did.push(`dictated ${await dictate(page, 'go on')}`)
        for (let k = Math.floor(roll() * 5); k > 0; k--) await type(one(['key', 'key', 'key', 'paste', 'Enter'] as const))
        const what = roll()
        if (what < 0.08) { did.push('palette'); await call(page, 'palette', 'open'); await type('key'); await type('paste'); await page.keyboard.press(roll() < 0.5 ? 'Escape' : keyOf(one(agents.slice(0, 5)).n)); await call(page, 'palette', 'close'); await type('key'); await type('Enter') }
        else if (what < 0.14) { did.push('running'); await call(page, 'running', 'open'); await type('key'); await page.keyboard.press(keyOf(one(agents.slice(0, 5)).n)); await type('key'); await type('paste'); await call(page, 'running', 'close'); await type('key'); await type('Enter') }
        else if (what < 0.2) { did.push('settings'); await call(page, 'settings', 'openSettings'); await type('key'); await type('paste'); await call(page, 'settings', 'closeSettings'); await type('key'); await type('Enter') }
        else if (what < 0.26) { did.push('page'); await call(page, 'page', 'setPage', one(['projects', 'feedback'])); await type('key'); await type('paste'); await type('Enter'); await call(page, 'page', 'setPage', 'agents'); await type('key'); await type('Enter') }
        else if (what < 0.36) { did.push('tab'); for (let k = 0; k < 6; k++) await page.keyboard.press(roll() < 0.5 ? 'Tab' : 'Shift+Tab'); await type('key') }
        else if (what < 0.42) {
          did.push('dialog')
          // Nobody asked for it, and the person is on their way to another agent.
          if (roll() < 0.5) await page.keyboard.press(keyOf(one(agents.slice(0, 5)).n))
          await page.evaluate(() => { void (window as unknown as W).__switch.dialog.getState().confirm({ title: 'An offer', message: 'From nowhere.' }) })
          await type('key'); await type('paste'); await type('key')
          await call(page, 'dialog', 'close'); await type('key'); await type('Enter')
        } else if (what < 0.48) {
          did.push('stage')
          await page.evaluate((later) => {
            const r = (window as unknown as W).__switch.retained.getState() as unknown as { stage: HTMLElement | null; registerStage(e: HTMLElement): void; unregisterStage(e: HTMLElement): void }
            const stage = r.stage
            if (!stage) throw new Error('no stage')
            r.unregisterStage(stage)
            setTimeout(() => r.registerStage(stage), later)
          }, Math.floor(roll() * 40))
          await type('key'); await type('paste'); await page.keyboard.press(keyOf(one(agents.slice(0, 5)).n)); await type('key')
        } else if (what < 0.56) {
          // Two has other tabs beside its Chat, and the Chat of four is split: not on the layer, but in its own place.
          const which = roll() < 0.6 ? 2 : 4
          did.push(which === 2 ? 'other tab' : 'split')
          await page.keyboard.press(keyOf(which))
          await page.evaluate(({ path, split, back }) => {
            const t = (window as unknown as W).__switch.tabs.getState() as unknown as { tabs: { id: string }[]; addTab(p: string): void; setActiveTab(id: string): void; splitActivePane(p: string, max: number): void }
            if (split) t.splitActivePane(path, 2)
            else if (back || t.tabs.length > 3) t.setActiveTab(t.tabs[0].id)
            else t.addTab(path)
          }, { path: agents[which - 1].path, split: which === 4, back: roll() < 0.5 })
          await type('key'); await type('paste'); await type('Enter')
        }
        if (roll() < 0.5) await page.waitForTimeout(Math.floor(roll() * 120))
      }
      await page.waitForTimeout(2500)

      // Everything that reached an agent: typed into its terminal, sent to it, or left in its box.
      const got: Record<string, string> = {}
      const add = (id: string, text: string): void => { got[id] = (got[id] ?? '') + text }
      for (const i of daemon.inputs) add(agents.find((a) => a.handle === i.agent)?.projectId ?? i.agent.replace('shell of ', ''), i.text)
      for (const c of daemon.calls) {
        const b = c.body as { addr?: string; text?: string; session_id?: string }
        if (c.path.endsWith('/thread/post')) add(agents.find((a) => a.handle === (b.addr ?? '').split('::')[0])?.projectId ?? `addr ${b.addr}`, b.text ?? '')
        if (c.path.endsWith('/terminal/send-message')) add(agents.find((a) => a.projectId === daemon.sessions.get(b.session_id ?? '')?.key)?.projectId ?? `session ${b.session_id}`, b.text ?? '')
      }
      for (const [id, text] of await page.evaluate(() => [...document.querySelectorAll<HTMLElement>('[data-retained-chat]')].map((c) => [c.dataset.retainedChat!, [...c.querySelectorAll<HTMLTextAreaElement>('textarea')].map((t) => t.value).join('')] as const))) add(id, text)
      const said = `SWITCH_SEED=${seed}\n${did.slice(-400).join(' ')}`
      const wrong = Object.entries(got).flatMap(([id, text]) => {
        const others = [...new Set(text.replace(/[^a-zQ]/g, ''))].filter((c) => c !== letterOf(id))
        return others.length ? [`${id} got ${others.join(',')} (${JSON.stringify(text.slice(0, 80))})`] : []
      })
      const letters = Object.values(got).join('').replace(/[^a-z]/g, '').length
      console.log(`seed ${seed}: ${did.filter((d) => d.startsWith('->')).length} switches, ${letters} letters arrived at ${Object.keys(got).length} agents`)
      const hidden = await page.evaluate(() => [...new Set((window as unknown as W).__wrong)])
      expect([...wrong, ...hidden], said).toEqual([])
      // Not because nothing arrives at all. (A chat being built has no terminal yet, on a far server for half a second,
      // and keys before that are lost, as they always were.)
      expect(letters).toBeGreaterThan(20)
      await page.close(); await daemon.close(); app.close()
    })
