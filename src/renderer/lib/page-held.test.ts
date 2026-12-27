// @vitest-environment jsdom
// The page is held by a dialog marked modal (aria-modal="true"), not by the
// role alone: an alert that covers nothing (a ringing call, a question in one
// pane) leaves the sidebar's edge and the pictures rail working.
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { pageHeld } from './page-held'

beforeEach(() => {
  // jsdom has no layout: every box is on screen, 100 by 40.
  vi.spyOn(Element.prototype, 'getBoundingClientRect').mockReturnValue({ x: 10, y: 10, left: 10, top: 10, right: 110, bottom: 50, width: 100, height: 40, toJSON: () => ({}) } as DOMRect)
})
afterEach(() => {
  vi.restoreAllMocks()
  document.body.replaceChildren()
})

it('guard: an alert dialog marked modal holds the page', () => {
  document.body.innerHTML = '<div data-scrim></div><div role="alertdialog" aria-modal="true">Delete?</div>'
  expect(pageHeld()).toBe(true)
})

it.each([
  ['a ringing call', '<div role="alertdialog" aria-label="Ada is calling you"><button>Answer</button></div>'],
  ['a question in one file pane', '<div role="alertdialog" aria-label="Someone is working on these"><button>Edit anyway</button></div>'],
])('guard: %s, an alert not marked modal, holds nothing; the pointer inside it still does', (_what, html) => {
  document.body.innerHTML = html
  expect(pageHeld()).toBe(false)
  expect(pageHeld(null, document.querySelector('button'))).toBe(true)
})
