// @vitest-environment jsdom
// The door for the window's keys: every listener for keys on `window` and `document` goes through it, and only what
// belongs on top hears keys while a screen stands there.

import { readFileSync, readdirSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { KEY_EVENTS, onTopOfScreen } from './key-door'
import { setTopScreen } from './top-screen'

const RENDERER = resolve(__dirname, '..')
const read = (p: string): string => readFileSync(join(RENDERER, p), 'utf8')
const sources = (dir = RENDERER): string[] =>
  readdirSync(dir, { withFileTypes: true }).flatMap((d) =>
    d.isDirectory() ? (d.name === 'zen-lib' ? [] : sources(join(dir, d.name))) : /\.tsx?$/.test(d.name) && !/\.(test|wktest)\./.test(d.name) ? [join(dir, d.name).slice(RENDERER.length + 1)] : [],
  )

let screen: HTMLElement
let field: HTMLInputElement
beforeEach(() => {
  document.body.innerHTML = '<div id="screen"><input></div>'
  screen = document.getElementById('screen')!
  field = screen.querySelector('input')!
})
afterEach(() => setTopScreen(null))
const press = (key: string, type = 'keydown', at: EventTarget = field): boolean => at.dispatchEvent(new KeyboardEvent(type, { key, bubbles: true, cancelable: true }))

describe('while a screen stands', () => {
  it.each([['window', window], ['document', document]] as const)('%s: a listener for any key event hears nothing, on the way down or up; then again', (_, target) => {
    for (const type of KEY_EVENTS)
      for (const capture of [true, false]) {
        const heard = vi.fn()
        target.addEventListener(type, heard, capture)
        setTopScreen(screen)
        field.dispatchEvent(new Event(type, { bubbles: true, cancelable: true }))
        document.body.dispatchEvent(new Event(type, { bubbles: true }))
        expect(heard, type).not.toHaveBeenCalled()
        setTopScreen(null)
        press('a', type)
        expect(heard, type).toHaveBeenCalledTimes(1)
        target.removeEventListener(type, heard, capture)
        press('a', type)
        expect(heard, `${type} removed`).toHaveBeenCalledTimes(1)
      }
  })

  it('the key goes on to the field: nothing is stopped or prevented, and what is drawn in the screen hears it', () => {
    const stopper = (e: Event): void => {
      e.preventDefault()
      e.stopImmediatePropagation()
    }
    const inScreen = vi.fn()
    window.addEventListener('keydown', stopper, true)
    screen.addEventListener('keydown', inScreen)
    setTopScreen(screen)
    expect(press('a')).toBe(true)
    expect(inScreen).toHaveBeenCalledTimes(1)
    window.removeEventListener('keydown', stopper, true)
  })

  it('what acts for an element hears it while that element is in the screen, asked for every key', () => {
    const heard = vi.fn()
    const under = document.body.appendChild(document.createElement('div'))
    let mine: Element | null = field
    window.addEventListener('keydown', onTopOfScreen(heard, () => mine), true)
    setTopScreen(screen)
    press('Escape')
    expect(heard).toHaveBeenCalledTimes(1)
    for (mine of [under, null]) press('Escape')
    expect(heard).toHaveBeenCalledTimes(1)
    setTopScreen(null)
    press('Escape')
    expect(heard).toHaveBeenCalledTimes(2)
    window.removeEventListener('keydown', heard, true)
  })

  it.each([['window', window], ['document', document]] as const)('%s: options may be null, for any event, added and taken away', (_, target) => {
    for (const type of ['keydown', 'click']) {
      const heard = vi.fn()
      target.addEventListener(type, heard, null as never)
      field.dispatchEvent(new Event(type, { bubbles: true }))
      target.removeEventListener(type, heard, null as never)
      field.dispatchEvent(new Event(type, { bubbles: true }))
      expect(heard, type).toHaveBeenCalledTimes(1)
    }
    expect(() => target.removeEventListener('click', null as never, null as never)).not.toThrow()
  })

  it('taken away by its signal, it can be added again', () => {
    const heard = vi.fn()
    const gone = new AbortController()
    window.addEventListener('keydown', heard, { once: true, signal: gone.signal })
    gone.abort()
    window.addEventListener('keydown', heard)
    press('a')
    press('b')
    expect(heard).toHaveBeenCalledTimes(2)
    window.removeEventListener('keydown', heard)
    // A signal that had already gone adds nothing.
    window.addEventListener('keydown', heard, { once: true, signal: gone.signal })
    window.addEventListener('keydown', heard)
    press('a')
    press('b')
    expect(heard).toHaveBeenCalledTimes(4)
    window.removeEventListener('keydown', heard)
  })

  it('a modifier let go is let go under it too; another key isn’t heard', () => {
    const up = vi.fn()
    window.addEventListener('keyup', up)
    setTopScreen(screen)
    press('Shift', 'keyup')
    press('a', 'keyup')
    expect(up).toHaveBeenCalledTimes(1)
    window.removeEventListener('keyup', up)
  })

  it('a listener for once is still to come; an object listens as well', () => {
    const once = vi.fn()
    const obj = { handleEvent: vi.fn() }
    window.addEventListener('keydown', once, { once: true })
    window.addEventListener('keydown', obj)
    setTopScreen(screen)
    press('a')
    setTopScreen(null)
    press('b')
    press('c')
    expect(once).toHaveBeenCalledTimes(1)
    expect(obj.handleEvent).toHaveBeenCalledTimes(2)
    window.removeEventListener('keydown', obj)
  })

  it('added twice it hears once; other events are not its business', () => {
    const heard = vi.fn()
    window.addEventListener('keydown', heard)
    window.addEventListener('keydown', heard)
    press('a')
    expect(heard).toHaveBeenCalledTimes(1)
    window.removeEventListener('keydown', heard)
    const click = vi.fn()
    window.addEventListener('click', click)
    setTopScreen(screen)
    field.click()
    expect(click).toHaveBeenCalledTimes(1)
    window.removeEventListener('click', click)
  })
})

describe('guard: nobody listens past the door', () => {
  const imports = (p: string): string[] => [...read(p).matchAll(/^import (?:[^'"]*from )?['"]([^'"]+)['"]/gm)].map((m) => m[1])

  it('index.tsx has it before the app: only the style and the dev frame come first', () => {
    const all = imports('index.tsx')
    expect(all.slice(0, all.indexOf('./lib/key-door') + 1)).toEqual(['./globals.css', './dev/room-frame-shim', './lib/key-door'])
    // The page has one way in, and nothing listens there before it.
    expect(readdirSync(RENDERER).filter((f) => f.endsWith('.html'))).toEqual(['index.html'])
    expect(read('index.html')).not.toMatch(/addEventListener\(\s*['"]key/)
  })

  it('what comes before the door, and with it, listens for no key', () => {
    for (const p of ['lib/top-screen.ts', 'dev/room-frame-shim.ts']) expect(read(p), p).not.toMatch(/addEventListener/)
    expect(imports('dev/room-frame-shim.ts')).toEqual([])
    expect(imports('lib/key-door.ts')).toEqual(['./top-screen'])
    expect(imports('lib/top-screen.ts')).toEqual(['react'])
  })

  it('nobody sets a key handler or takes the plain addEventListener', () => {
    const past = sources().filter((p) => /\b(window|document|document\.body|globalThis)\.onkey(down|up|press)\s*=|EventTarget\.prototype\.addEventListener|(document\.body|document\.documentElement)\.addEventListener\(\s*['"](key|beforeinput|paste|cut|copy)/.test(read(p)))
    expect(past).toEqual([])
  })

  it('who may act on top: a new one is a choice made here, and names its element (`onTopOfScreen` asks for it)', () => {
    const users = sources().filter((p) => p !== 'lib/key-door.ts' && /onTopOfScreen\(/.test(read(p)))
    expect(users.sort()).toEqual([
      // A question that can't wait (`overSignIn`: quitting, an update).
      'components/ConfirmDialog/ConfirmDialog.tsx',
      // Drawn on the screen's own bar: Escape closes them.
      'components/TopBar/K2MarkButton.tsx',
      'components/TopBar/ServerSwitcher.tsx',
      // For the dialog on top: Escape, Enter.
      'components/ui/dialog-cancel.tsx',
      'lib/dialog-keys.ts',
      // The screen itself: Tab goes round in it.
      'lib/sign-in-on-top.ts',
      // Counts what the person did, wherever the cursor is; takes no key.
      'lib/still-asked.ts',
    ])
  })
})

it('guard: a field for a secret that can show it says so (it is emptied under the sign-in screen)', () => {
  const bare: string[] = []
  for (const p of sources()) {
    const lines = read(p).split('\n')
    lines.forEach((l, i) => {
      if (/type=\{[^}]*\?\s*'text'\s*:\s*'password'/.test(l) && !lines.slice(i - 12, i + 12).join('\n').includes('data-secret-field')) bare.push(`${p}:${i + 1}`)
      if (/WebkitTextSecurity/.test(l) && !lines.slice(i - 12, i + 12).join('\n').includes('data-secret-field')) bare.push(`${p}:${i + 1}`)
    })
  }
  expect(bare).toEqual([])
})
