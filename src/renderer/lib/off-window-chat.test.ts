// @vitest-environment jsdom
// A chat that is out of sight gets no key, no paste and no cursor, whoever sends them there.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { dialogOpened } from './dialog-keys'
import { guardOffWindowChats, PARKED_ATTR } from './off-window-chat'

let open: () => void
let seen: string[]
const el = (id: string): HTMLElement => document.getElementById(id)!

beforeEach(() => {
  document.body.innerHTML = `
    <div id="away" ${PARKED_ATTR}=""><textarea id="away-box"></textarea><button id="away-stop">Stop</button></div>
    <div data-pinned-chat-hidden-host=""><textarea id="host-box"></textarea></div>
    <div id="here"><textarea id="here-box"></textarea></div>`
  seen = []
  for (const id of ['away-box', 'away-stop', 'host-box', 'here-box'])
    for (const type of ['keydown', 'keypress', 'beforeinput', 'paste', 'cut', 'drop', 'compositionstart', 'compositionupdate', 'compositionend', 'input', 'mousedown', 'click'])
      el(id).addEventListener(type, () => seen.push(`${id} ${type}`))
  open = guardOffWindowChats()
})
afterEach(() => open())

describe('a chat out of sight', () => {
  it('never keeps the cursor: parked or in the hidden host, a box or a button', () => {
    for (const id of ['away-box', 'away-stop', 'host-box']) {
      el(id).focus()
      expect(document.activeElement, id).toBe(document.body)
    }
    el('here-box').focus()
    expect(document.activeElement).toBe(el('here-box'))
  })

  it('gets nothing a person does: a key, a paste, an Enter, a word begun, a press', () => {
    for (const id of ['away-box', 'away-stop', 'host-box'])
      for (const type of ['keydown', 'keypress', 'beforeinput', 'paste', 'cut', 'drop', 'compositionstart', 'mousedown', 'click']) {
        const e = new Event(type, { bubbles: true, cancelable: true })
        el(id).dispatchEvent(e)
        expect(e.defaultPrevented, `${id} ${type}`).toBe(true)
      }
    expect(seen).toEqual([])
    el('here-box').dispatchEvent(new Event('keydown', { bubbles: true, cancelable: true }))
    expect(seen).toEqual(['here-box keydown'])
  })

  it('dictation that goes on after the switch goes nowhere: not the words, not their end, not what the browser writes by itself', () => {
    const box = el('away-box') as HTMLTextAreaElement
    box.value = 'as far as it got'
    for (const type of ['compositionupdate', 'compositionend']) box.dispatchEvent(new CompositionEvent(type, { bubbles: true, data: 'and more' }))
    for (const inputType of ['insertCompositionText', 'insertFromComposition', 'insertReplacementText', 'insertText']) {
      // The browser doesn't ask for these (`cancelable: false`): it writes them, then says so.
      box.dispatchEvent(new InputEvent('beforeinput', { bubbles: true, cancelable: false, inputType }))
      box.value += ' and more'
      box.dispatchEvent(new InputEvent('input', { bubbles: true, inputType }))
      expect(box.value, inputType).toBe('as far as it got')
    }
    expect(seen).toEqual([])
  })

  it('an old draft never comes back over a newer one: the browser asks to write, writes nothing, and writes unasked a visit later', () => {
    const box = el('away-box') as HTMLTextAreaElement
    box.value = 'old draft'
    box.dispatchEvent(new InputEvent('beforeinput', { bubbles: true, cancelable: false, inputType: 'insertCompositionText' }))
    // Back on screen: more is written, and the person leaves again.
    el('away').removeAttribute(PARKED_ATTR)
    box.focus()
    box.value = 'old draft and a new paragraph'
    el('away').setAttribute(PARKED_ATTR, '')
    box.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertReplacementText' }))
    expect(box.value).toBe('old draft and a new paragraph')
  })

  it('nor within one absence: what a box held is used once', () => {
    const box = el('away-box') as HTMLTextAreaElement
    box.value = 'old draft'
    box.dispatchEvent(new InputEvent('beforeinput', { bubbles: true, cancelable: false, inputType: 'insertCompositionText' }))
    box.value = 'old draft Q'
    box.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertCompositionText' }))
    expect(box.value).toBe('old draft')
    // The app itself puts a newer one there (the draft read again from the daemon).
    box.value = 'newer draft'
    box.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText' }))
    expect(box.value).toBe('newer draft')
  })

  it.each(['compositionupdate', 'compositionend'])('a terminal left in the middle of dictation is empty after %s, also when no input follows', (last) => {
    const box = el('away-box') as HTMLTextAreaElement
    box.setAttribute('data-k2-shadow-input', '')
    box.value = 'said before the switch'
    box.dispatchEvent(new CompositionEvent(last, { bubbles: true, data: 'and more' }))
    expect(box.value).toBe('')
    expect(seen).toEqual([])
  })

  it('a terminal left behind keeps nothing that would go out with the next key typed there', () => {
    const box = el('away-box') as HTMLTextAreaElement
    box.setAttribute('data-k2-shadow-input', '')
    box.value = 'late words'
    box.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText' }))
    expect(box.value).toBe('')
    expect(seen).toEqual([])
  })

  it('a dialog that closes after a switch does not give the cursor back to the agent that was left', async () => {
    // The gate off: the dialog must not even try.
    open()
    const box = el('here-box')
    box.focus()
    const dialog = document.createElement('div')
    dialog.innerHTML = '<input id="search">'
    document.body.append(dialog)
    const closed = dialogOpened(1, () => dialog, { asked: true, dim: true })
    el('search').focus()
    // Chosen in the dialog: another agent.
    el('here').setAttribute(PARKED_ATTR, '')
    const focus = vi.spyOn(box, 'focus')
    dialog.remove()
    closed()
    await Promise.resolve()
    expect(focus).not.toHaveBeenCalled()
    expect(document.activeElement).toBe(document.body)
    open = guardOffWindowChats()
  })
  it('a dialog that opens by itself takes the cursor: never the box of the agent that was left', () => {
    // The gate off: the dialog must not even try.
    open()
    const box = el('here-box')
    box.focus()
    el('here').setAttribute(PARKED_ATTR, '')
    const focus = vi.spyOn(box, 'focus')
    const dialog = document.createElement('div')
    dialog.innerHTML = '<input id="offer">'
    document.body.append(dialog)
    el('offer').focus()
    dialogOpened(2, () => dialog, { dim: true })
    expect(focus).not.toHaveBeenCalled()
    expect(dialog.contains(document.activeElement)).toBe(true)
    open = guardOffWindowChats()
  })

  it('a chat out of sight is never where the cursor was, for a dialog that opens after', () => {
    open()
    const here = el('here-box')
    here.focus()
    // Focus that the gate would have undone: told to the dialogs all the same.
    el('away-box').dispatchEvent(new FocusEvent('focusin', { bubbles: true }))
    const dialog = document.createElement('div')
    dialog.innerHTML = '<input id="offer">'
    document.body.append(dialog)
    const focus = vi.spyOn(here, 'focus')
    el('offer').focus()
    dialogOpened(4, () => dialog, { dim: true })
    // Back to the box the person was typing in, which is on screen.
    expect(focus).toHaveBeenCalled()
    open = guardOffWindowChats()
  })

  it('a dialog waiting for its turn that takes the cursor itself keeps it, when the agent typed to has gone out of sight', () => {
    open()
    const box = el('here-box')
    box.focus()
    const dialog = document.createElement('div')
    dialog.innerHTML = '<input id="offer">'
    document.body.append(dialog)
    dialogOpened(3, () => dialog, { dim: true })
    el('here').setAttribute(PARKED_ATTR, '')
    const focus = vi.spyOn(box, 'focus')
    el('offer').focus()
    expect(focus).not.toHaveBeenCalled()
    expect(document.activeElement).toBe(el('offer'))
    open = guardOffWindowChats()
  })
})
