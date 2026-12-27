// @vitest-environment jsdom
// Dictation and composed words into a terminal, and what a switch to another agent in the middle leaves behind.
import { afterEach, beforeEach, expect, it } from 'vitest'
import { guardOffWindowChats, PARKED_ATTR } from '@/lib/off-window-chat'
import { bindShadowInput, notComposing, type Composing } from './shadowInput'

let el: HTMLTextAreaElement
let chat: HTMLElement
let sent: string[]
let composing: Composing
let undo: (() => void)[]

beforeEach(() => {
  document.body.innerHTML = '<div id="chat"><textarea data-k2-shadow-input></textarea></div><textarea id="other"></textarea>'
  chat = document.getElementById('chat')!
  el = chat.querySelector('textarea')!
  sent = []
  composing = notComposing()
  undo = [guardOffWindowChats(), bindShadowInput(el, composing, (t) => void sent.push(t), () => {})]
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
  expect(composing).toEqual({ on: false, written: 0 })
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
