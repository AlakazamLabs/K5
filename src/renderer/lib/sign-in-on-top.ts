// The sign-in screen covers the window, with the app still mounted under it
// (and dialogs beside it, at the top of the page). While it stands, nothing
// but the screen takes keys, presses or a screen reader: the rest is `inert`
// and out of sight, what opens meanwhile too. `inert` keeps the cursor and
// presses out, not what listens on the window itself: keys (lib/key-door.ts),
// menu commands and dropped files ask lib/top-screen.ts. Tab goes round in the
// screen. Fields for a secret under it are emptied. Afterwards all of it is
// back as it was, the cursor with it.

import { useLayoutEffect, type RefObject } from 'react'
import { dialogOpened, dimOpened } from '@/lib/dialog-keys'
import { rememberFocus } from '@/lib/focus-return'
import { onTopOfScreen } from '@/lib/key-door'
import { setTopScreen, TOP_SCREEN_HOST_ATTR } from '@/lib/top-screen'

/** On what stands under the screen (globals.css hides it). */
export const UNDER_SIGN_IN_ATTR = 'data-under-sign-in'

/** A field that holds a secret and may show it (`type` turned to text, a box
 *  of several lines) says so with this. */
export const SECRET_FIELD_ATTR = 'data-secret-field'

function emptySecrets(root: Element): void {
  for (const el of root.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>(`input[type="password"], [${SECRET_FIELD_ATTR}]`)) {
    if (el.value === '') continue
    // The way a person's typing arrives, so the form's own state is empty too.
    const kind = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement : HTMLInputElement
    Object.getOwnPropertyDescriptor(kind.prototype, 'value')?.set?.call(el, '')
    el.dispatchEvent(new Event('input', { bubbles: true }))
  }
}

const STOPS = 'a[href], button, input:not([type="hidden"]), select, textarea, [tabindex]'

function shown(el: HTMLElement): boolean {
  for (let at: HTMLElement | null = el; at; at = at.parentElement) if (getComputedStyle(at).display === 'none') return false
  return getComputedStyle(el).visibility !== 'hidden'
}

/** Tab goes round in the screen; with a question on it, in the question. */
function tabRound(screen: HTMLElement): () => void {
  const onKey = (e: KeyboardEvent): void => {
    if (e.key !== 'Tab' || e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey) return
    const box = [...screen.querySelectorAll<HTMLElement>(`[${TOP_SCREEN_HOST_ATTR}] [data-dialog-box]`)].at(-1) ?? screen
    const stops = [...box.querySelectorAll<HTMLElement>(STOPS)].filter((el) => el.tabIndex >= 0 && !el.matches(':disabled') && !el.closest('[inert], [hidden]') && shown(el))
    const at = document.activeElement
    const inside = at !== null && at !== box && box.contains(at)
    // Between its ends the browser knows the way.
    if (inside && at !== stops.at(e.shiftKey ? 0 : -1)) return
    e.preventDefault()
    e.stopImmediatePropagation()
    ;(stops.at(e.shiftKey ? -1 : 0) ?? box).focus()
  }
  window.addEventListener('keydown', onTopOfScreen(onKey, () => screen), true)
  return () => window.removeEventListener('keydown', onKey, true)
}

/** Its number among the dialogs (theirs count up from 1). */
const SCREEN_ID = 0

/** Everything but `screen` waits until the returned function runs. */
export function coverWindow(screen: HTMLElement): () => void {
  const back = rememberFocus()
  setTopScreen(screen)
  /** What was put away, and whether the app wants it inert by itself. */
  const wasInert = new Map<Element, boolean>()
  // The app makes something of its own inert, or no longer, meanwhile: that is
  // how it is afterwards, not before.
  const asks = new MutationObserver((changes) => {
    for (const el of new Set(changes.map((c) => c.target as Element))) {
      wasInert.set(el, el.hasAttribute('inert'))
      el.setAttribute('inert', '')
    }
    asks.takeRecords()
  })
  const put = (el: Element): void => {
    if (el.contains(screen) || wasInert.has(el) || el.matches('script, style, link')) return
    emptySecrets(el)
    wasInert.set(el, el.hasAttribute('inert'))
    el.setAttribute('inert', '')
    el.setAttribute(UNDER_SIGN_IN_ATTR, '')
    asks.observe(el, { attributeFilter: ['inert'] })
    // Our own doing.
    asks.takeRecords()
  }
  // Beside the screen, and beside each box it is in.
  const levels: Element[] = []
  for (let at = screen.parentElement; at && at !== document.documentElement; at = at.parentElement) levels.push(at)
  const putAll = (): void => levels.forEach((level) => [...level.children].forEach(put))
  putAll()
  const watch = new MutationObserver(putAll)
  for (const level of levels) watch.observe(level, { childList: true })
  if (back && !screen.contains(back.element)) back.element.blur()
  const undim = dimOpened(screen)
  const tabs = tabRound(screen)
  // On top as a dialog is.
  const closed = dialogOpened(SCREEN_ID, () => screen, { asked: true, dim: true })
  return () => {
    watch.disconnect()
    asks.disconnect()
    tabs()
    closed()
    undim()
    setTopScreen(null)
    for (const [el, was] of wasInert) {
      el.removeAttribute(UNDER_SIGN_IN_ATTR)
      if (!was) el.removeAttribute('inert')
    }
    const now = document.activeElement
    if (!now || now === document.body || screen.contains(now)) back?.restore()
  }
}

/** `coverWindow` while the component with `screen` is mounted (one box all
 *  along). At once, before the screen's own first focus. */
export function useCoverWindow(screen: RefObject<HTMLElement | null>): void {
  useLayoutEffect(() => (screen.current ? coverWindow(screen.current) : undefined), [screen])
}
