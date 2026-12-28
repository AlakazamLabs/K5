// @vitest-environment jsdom
// A terminal coming into view takes the cursor only from nobody: never from a
// field someone can see, and never put off by one the app has just hidden. The
// app marks each hidden tab, pane and parked chat `aria-hidden`; WebKit leaves
// the cursor in the field there for a moment (as jsdom does), and the terminal
// coming into view used to decline because of it, so nothing had the cursor.

import { afterEach, describe, expect, it } from 'vitest'
import { focusTerminalShadowIfSafe } from './terminal-focus'

const TERMINAL = '<div data-terminal-container><textarea id="shell"></textarea></div>'
afterEach(() => document.body.replaceChildren())

function cursorAfter(html: string, from: string): string {
  document.body.innerHTML = html + TERMINAL
  document.getElementById(from)!.focus()
  expect(document.activeElement?.id).toBe(from)
  const shell = document.getElementById('shell')!
  focusTerminalShadowIfSafe(shell, shell.parentElement)
  return document.activeElement!.id
}

describe('guard: a terminal coming into view', () => {
  it.each([
    ['the old tab’s terminal', '<div aria-hidden="true" style="display: none"><div data-terminal-container><textarea id="old"></textarea></div></div>'],
    ['the old tab’s message box', '<div aria-hidden="true"><div data-compose-bar><textarea id="old"></textarea></div></div>'],
    ['an editor in a pane behind another', '<div aria-hidden="true"><div id="old" contenteditable="true" tabindex="0"></div></div>'],
  ])('guard: takes the cursor when it is still in %s, which the app has hidden', (_what, html) => {
    expect(cursorAfter(html, 'old')).toBe('shell')
  })

  it('guard: in the "Needs you" window it takes nothing from where the cursor rests; drawn anew while it had the cursor, it takes it back', () => {
    document.body.innerHTML = `<div data-ny-agent tabindex="-1" id="rests">${TERMINAL}</div>`
    const rests = document.getElementById('rests')!
    const take = (): string => {
      const shell = document.getElementById('shell')!
      focusTerminalShadowIfSafe(shell, shell.parentElement)
      return document.activeElement!.id
    }
    rests.focus()
    expect(take()).toBe('rests')
    document.getElementById('shell')!.focus()
    rests.innerHTML = TERMINAL
    expect(document.activeElement).toBe(document.body)
    expect(take()).toBe('shell')
  })

  it.each([
    ['the message box in sight', '<div aria-hidden="false"><div data-compose-bar><textarea id="here"></textarea></div></div>'],
    ['a message box with a hidden layer behind its text', '<div data-compose-bar><div aria-hidden="true">words</div><textarea id="here"></textarea></div>'],
    ['an editor with hidden carets and bullets in it', '<div class="cm-editor"><div class="cm-layer" aria-hidden="true"></div><div id="here" contenteditable="true" tabindex="0"><span aria-hidden="true">•</span>words</div></div>'],
    ['a name being changed', '<input id="here" type="text" />'],
    ['a search', '<input id="here" type="search" />'],
    ['a dialog’s field', '<div data-scrim></div><div role="dialog" aria-modal="true"><input id="here" type="text" /></div>'],
    ['the terminal in the other half of a split', '<div aria-hidden="false"><div data-terminal-container><textarea id="here"></textarea></div></div>'],
    ['a field in Settings', '<div data-settings-shell><input id="here" type="text" /></div><div aria-hidden="true"></div>'],
  ])('guard: leaves it in %s', (_what, html) => {
    expect(cursorAfter(html, 'here')).toBe('here')
  })
})

// A dialog open in front: a terminal behind it takes nothing (a key meant for
// the dialog must never reach a terminal); one inside the dialog does; and
// once the dialog is gone, the terminal behind takes it again.
describe('guard: a terminal and an open dialog', () => {
  const take = (id: string): string => {
    const shell = document.getElementById(id)!
    focusTerminalShadowIfSafe(shell, shell.parentElement)
    return document.activeElement === document.body ? 'body' : (document.activeElement?.id ?? '')
  }

  it('guard: a terminal behind an open dialog takes nothing, from nobody or from the dialog\'s box', () => {
    document.body.innerHTML = '<div data-terminal-container><textarea id="behind"></textarea></div><div role="dialog" aria-modal="true" tabindex="-1" id="box"><button id="x">×</button></div>'
    expect(take('behind')).toBe('body')
    document.getElementById('box')!.focus()
    expect(take('behind')).toBe('box')
  })

  it('guard: a terminal inside the open dialog takes it', () => {
    document.body.innerHTML = '<div role="dialog" aria-modal="true" tabindex="-1" id="box"><div data-terminal-container><textarea id="inside"></textarea></div></div>'
    document.getElementById('box')!.focus()
    expect(take('inside')).toBe('inside')
  })

  it('guard: the dialog gone, the terminal behind takes it as before', () => {
    document.body.innerHTML = '<div data-terminal-container><textarea id="behind"></textarea></div><div role="dialog" aria-modal="true" id="box"></div>'
    expect(take('behind')).toBe('body')
    document.getElementById('box')!.remove()
    expect(take('behind')).toBe('behind')
  })
})

describe('guard: a terminal and a popover that isn\'t modal', () => {
  const take = (id: string): string => {
    const shell = document.getElementById(id)!
    focusTerminalShadowIfSafe(shell, shell.parentElement)
    return document.activeElement === document.body ? 'body' : (document.activeElement?.id ?? '')
  }

  it('guard: a tour callout open somewhere, the cursor on nothing: the terminal takes it (a tab switch, a reconnect)', () => {
    document.body.innerHTML = '<div data-terminal-container><textarea id="shell"></textarea></div><div role="dialog" aria-label="Tip">Try the Thread</div>'
    expect(take('shell')).toBe('shell')
  })

  it('guard: the cursor in a popover that isn\'t modal: it stays there', () => {
    document.body.innerHTML = '<div data-terminal-container><textarea id="shell"></textarea></div><div role="dialog"><div id="pop" tabindex="-1">Keep awake</div></div>'
    document.getElementById('pop')!.focus()
    expect(take('shell')).toBe('pop')
  })

  it('guard: an alert dialog that holds the page (marked modal, over a scrim): the terminal behind takes nothing', () => {
    document.body.innerHTML = '<div data-terminal-container><textarea id="shell"></textarea></div><div data-scrim></div><div role="alertdialog" aria-modal="true">Delete?</div>'
    expect(take('shell')).toBe('body')
  })

  // Modal means aria-modal="true"; the role only says what a dialog is.
  it.each([
    ['a ringing call', '<div role="alertdialog" aria-label="Ada is calling you"><button id="in">Answer</button></div>'],
    ['a question in one file pane', '<div style="position: absolute"><div role="alertdialog" aria-label="Someone is working on these"><button id="in">Edit anyway</button></div></div>'],
  ])('guard: %s on screen, an alert that holds nothing: the terminal takes the cursor from nobody, and never from a button in it', (_what, html) => {
    document.body.innerHTML = '<div data-terminal-container><textarea id="shell"></textarea></div>' + html
    expect(take('shell')).toBe('shell')
    document.getElementById('in')!.focus()
    expect(take('shell')).toBe('in')
  })
})

