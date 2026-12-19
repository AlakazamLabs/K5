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
    for (const type of ['keydown', 'keypress', 'beforeinput', 'paste', 'cut', 'drop', 'compositionstart', 'compositionend', 'input', 'mousedown', 'click'])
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

  it('a word being composed as the person left is finished where it was begun', () => {
    el('away-box').dispatchEvent(new InputEvent('beforeinput', { bubbles: true, cancelable: true, inputType: 'insertCompositionText' }))
    el('away-box').dispatchEvent(new Event('compositionend', { bubbles: true }))
    el('away-box').dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertCompositionText' }))
    expect(seen).toEqual(['away-box beforeinput', 'away-box compositionend', 'away-box input'])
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
})
