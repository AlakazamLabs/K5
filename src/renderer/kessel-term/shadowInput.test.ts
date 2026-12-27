// @vitest-environment jsdom
// Dictation and composed words into a terminal, and what a switch to another agent in the middle leaves behind.
import { readFileSync } from 'fs'
import { dirname, join } from 'path'
import { fileURLToPath } from 'url'
import { act, renderHook } from '@testing-library/react'
import { afterEach, beforeEach, expect, it } from 'vitest'
import { guardOffWindowChats, PARKED_ATTR } from '@/lib/off-window-chat'
import { useEmptyOnGateChange } from './input-gate'
import { bindShadowInput, dropComposing, KEEPS_COMPOSING, notComposing, otherSend, type Composing } from './shadowInput'

let el: HTMLTextAreaElement
let chat: HTMLElement
let sent: string[]
let composing: Composing
let undo: (() => void)[]
const send = (t: string): void => {
  otherSend(composing)
  sent.push(t)
}

beforeEach(() => {
  document.body.innerHTML = '<div id="chat"><textarea data-k2-shadow-input></textarea></div><textarea id="other"></textarea>'
  chat = document.getElementById('chat')!
  el = chat.querySelector('textarea')!
  sent = []
  composing = notComposing()
  // As the pane's own send: every send asks `otherSend` first, the composition's own too.
  undo = [guardOffWindowChats(), bindShadowInput(el, composing, send, () => {})]
  el.focus()
})
afterEach(() => undo.forEach((f) => f()))

const say = (type: string, data = ''): void => void el.dispatchEvent(new CompositionEvent(type, { bubbles: true, data }))

it('the words are at the prompt as they are spoken, each guess in place of the last', () => {
  say('compositionstart')
  say('compositionupdate', 'their')
  say('compositionupdate', 'their 👍')
  say('compositionend', 'there 👍')
  expect(sent).toEqual(['their', '\x7f'.repeat(5), 'their 👍', '\x7f'.repeat(7), 'there 👍'])
  expect(composing).toEqual({ on: false, written: 0, paused: false })
})

it('a switch in the middle: what was written stays, the rest goes nowhere, and the keys work on coming back', () => {
  say('compositionstart')
  say('compositionupdate', 'hello')
  chat.setAttribute(PARKED_ATTR, '')
  el.blur()
  say('compositionupdate', 'hello world')
  say('compositionend', 'hello world')
  el.value = 'hello world'
  el.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertFromComposition' }))
  expect(sent).toEqual(['hello'])
  // Back: nothing is taken back or sent again, and the terminal isn't waiting for an end that never came.
  chat.removeAttribute(PARKED_ATTR)
  el.focus()
  expect(composing.on).toBe(false)
  say('compositionend', 'hello world')
  el.value = 'x'
  el.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText' }))
  expect(sent).toEqual(['hello', 'x'])
})

it('the cursor to another box of the same agent: the words are finished here, also when their end comes after', () => {
  say('compositionstart')
  say('compositionupdate', 'ni')
  document.getElementById('other')!.focus()
  say('compositionend', 'ni')
  expect(sent).toEqual(['ni', '\x7f\x7f', 'ni'])
})

const input = (value: string, inputType: string, isComposing = false): void => {
  el.value = value
  el.dispatchEvent(new InputEvent('input', { bubbles: true, inputType, isComposing }))
}

it('guard: the committing input after the end (as WebKit sends it): the words go in once', () => {
  say('compositionstart')
  say('compositionupdate', 'é')
  say('compositionend', 'é')
  input('é', 'insertFromComposition')
  expect(sent).toEqual(['é', '\x7f', 'é'])
})

it('guard: the committing input before the end (as Chrome can send it): the words go in once', () => {
  say('compositionstart')
  say('compositionupdate', 'é')
  input('é', 'insertCompositionText', true)
  say('compositionend', 'é')
  expect(sent).toEqual(['é', '\x7f', 'é'])
})

it('guard: words of a composition that ended out of sight (no composition on): an input of them sends nothing, either way round', () => {
  input('stale', 'insertCompositionText', true)
  input('stale', 'insertFromComposition')
  expect(sent).toEqual([])
  expect(el.value).toBe('')
})

it('guard: plain text the system inserts (dictation without composing, Services) still goes in', () => {
  input('hello', 'insertText')
  expect(sent).toEqual(['hello'])
})

// The cursor back in the middle of words being composed, in a terminal that keeps the cursor (the window lost it for a
// moment, the pane focused its box again): nothing lost, nothing twice, and keys work at once.

/** What the prompt holds after everything sent: one character taken back for each DEL. */
const prompt = (): string => {
  const out: string[] = []
  for (const ch of [...sent.join('')]) {
    if (ch === '\x7f') out.pop()
    else out.push(ch)
  }
  return out.join('')
}
const refocus = (): void => {
  el.blur()
  el.focus()
}

it('guard: a refocus between two guesses: the whole sentence at the prompt, once', () => {
  say('compositionstart')
  say('compositionupdate', 'Hello')
  refocus()
  expect(composing.on).toBe(false)
  say('compositionupdate', 'Hello world')
  say('compositionend', 'Hello world, how')
  input('Hello world, how', 'insertFromComposition')
  expect(prompt()).toBe('Hello world, how')
  expect(sent).toEqual(['Hello', '\x7f'.repeat(5), 'Hello world', '\x7f'.repeat(11), 'Hello world, how'])
  expect(composing).toEqual({ on: false, written: 0, paused: false })
})

it('guard: a refocus and then only the end: the whole sentence, once, either order of its input', () => {
  say('compositionstart')
  say('compositionupdate', 'Hello')
  refocus()
  say('compositionend', 'Hello world')
  input('Hello world', 'insertFromComposition')
  expect(prompt()).toBe('Hello world')
  sent = []
  say('compositionstart')
  say('compositionupdate', 'ni')
  refocus()
  input('nihao', 'insertCompositionText', true)
  say('compositionend', 'nihao')
  expect(sent).toEqual(['ni', '\x7f\x7f', 'nihao'])
})

it('guard: two refocuses: the words carry on from where they were, once', () => {
  say('compositionstart')
  say('compositionupdate', 'Hello')
  refocus()
  refocus()
  say('compositionupdate', 'Hello world')
  say('compositionend', 'Hello world')
  expect(prompt()).toBe('Hello world')
  expect(sent).toEqual(['Hello', '\x7f'.repeat(5), 'Hello world', '\x7f'.repeat(11), 'Hello world'])
})

it('guard: the end before the refocus: once, and the input after it sends nothing more', () => {
  say('compositionstart')
  say('compositionupdate', 'Hello')
  say('compositionend', 'Hello')
  refocus()
  input('Hello', 'insertFromComposition')
  expect(sent).toEqual(['Hello', '\x7f'.repeat(5), 'Hello'])
})

it('guard: an empty guess after a refocus takes the words back; the end writes its own', () => {
  say('compositionstart')
  say('compositionupdate', 'Hello')
  refocus()
  say('compositionupdate', '')
  expect(prompt()).toBe('')
  say('compositionend', 'Hi')
  expect(prompt()).toBe('Hi')
})

it('guard: characters outside the basic plane: one DEL each, also after a refocus', () => {
  say('compositionstart')
  say('compositionupdate', 'hi 👍')
  refocus()
  say('compositionend', 'hi 👍!')
  expect(sent).toEqual(['hi 👍', '\x7f'.repeat(4), 'hi 👍!'])
})

it('guard: a key after the refocus: the late end takes nothing back and writes nothing', () => {
  say('compositionstart')
  say('compositionupdate', 'Hello')
  refocus()
  el.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, key: 'x' }))
  say('compositionend', 'Hello world')
  input('Hello world', 'insertFromComposition')
  expect(sent).toEqual(['Hello'])
  expect(composing).toEqual({ on: false, written: 0, paused: false })
})

it('guard: a modifier or a key of the input method after the refocus: the words still carry on', () => {
  say('compositionstart')
  say('compositionupdate', 'Hello')
  refocus()
  el.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, key: 'Shift' }))
  el.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, key: 'Process', keyCode: 229 }))
  say('compositionupdate', 'Hello World')
  say('compositionend', 'Hello World')
  expect(prompt()).toBe('Hello World')
})

it('guard: other text after the refocus (Services, plain dictation): it goes in, and the late end deletes none of it', () => {
  say('compositionstart')
  say('compositionupdate', 'Hello')
  refocus()
  input('zz', 'insertText')
  say('compositionend', 'Hello world')
  expect(sent).toEqual(['Hello', 'zz'])
})

it('guard: a new composition after the refocus: the paused words stay as written', () => {
  say('compositionstart')
  say('compositionupdate', 'Hello')
  refocus()
  say('compositionstart')
  say('compositionupdate', 'é')
  say('compositionend', 'é')
  expect(prompt()).toBe('Helloé')
})

it('guard: the pane lets go while paused (its gate shut or opened): nothing more of the words, no deletes', () => {
  say('compositionstart')
  say('compositionupdate', 'ab')
  refocus()
  dropComposing(composing)
  say('compositionupdate', 'abc')
  say('compositionend', 'abc')
  input('abc', 'insertFromComposition')
  expect(sent).toEqual(['ab'])
  expect(el.value).toBe('')
})

it('guard: the chat leaves the screen while paused: what was written stays, the rest goes nowhere', () => {
  say('compositionstart')
  say('compositionupdate', 'hello')
  refocus()
  chat.setAttribute(PARKED_ATTR, '')
  el.blur()
  chat.removeAttribute(PARKED_ATTR)
  el.focus()
  say('compositionend', 'hello world')
  expect(sent).toEqual(['hello'])
})

it('guard: another send in the pause (a paste, a drop, a command from a button): the late end deletes none of it', () => {
  say('compositionstart')
  say('compositionupdate', 'Hello')
  refocus()
  send('pasted text')
  say('compositionupdate', 'Hello world')
  say('compositionend', 'Hello world')
  input('Hello world', 'insertFromComposition')
  expect(sent).toEqual(['Hello', 'pasted text'])
  expect(prompt()).toBe('Hellopasted text')
})

it('guard: words being composed for one session never reach the next one in the same pane', () => {
  say('compositionstart')
  say('compositionupdate', 'Hello')
  const ref = <T,>(current: T): { current: T } => ({ current })
  const refs = { composingRef: ref(composing), shadowInputRef: ref<HTMLTextAreaElement | null>(el), mouseWheelAccumRef: ref(0), mouseWheelRafRef: ref<number | null>(null), sgrCancelRef: ref<(() => void) | null>(null), sgrDragRef: ref<unknown>(null), pendingInputRef: ref<unknown>(null) }
  const { rerender } = renderHook(({ sessionId }) => useEmptyOnGateChange(true, { ...refs, sessionId }), { initialProps: { sessionId: 's1' } })
  // Begun under the first session (mounting the pane drops what came before it).
  say('compositionstart')
  say('compositionupdate', 'Hello')
  act(() => rerender({ sessionId: 's1' }))
  expect(composing).toEqual({ on: true, written: 5, paused: false })
  act(() => rerender({ sessionId: 's2' }))
  expect(composing).toEqual({ on: false, written: 0, paused: false })
  sent = []
  say('compositionupdate', 'Hello world')
  say('compositionend', 'Hello world')
  expect(sent).toEqual([])
})

it('guard: what may keep words being composed: only the wheel, pointer movement and the release of a drag, and only by saying so', () => {
  const pane = readFileSync(join(dirname(fileURLToPath(import.meta.url)), 'TerminalPane.tsx'), 'utf8')
  const keeps = pane.split('\n').filter((l) => l.includes('KEEPS_COMPOSING') && !l.startsWith('import'))
  expect(keeps.map((l) => (/'motion'/.test(l) ? 'motion' : /'release'/.test(l) ? 'release' : /seq\.repeat\(ticks\)/.test(l) ? 'wheel' : l.trim()))).toEqual(['motion', 'release', 'wheel'])
  expect(pane).not.toMatch(/keepsComposing/)
  // And it keeps them: nothing else ends them by saying so.
  say('compositionstart')
  say('compositionupdate', 'Hello')
  otherSend(composing, KEEPS_COMPOSING)
  expect(composing.on).toBe(true)
  otherSend(composing)
  expect(composing.on).toBe(false)
})
