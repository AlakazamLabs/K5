// The screen that stands on top of the whole window (the sign-in screen), if
// one does: everything under it waits (lib/sign-in-on-top.ts). One answer for
// all that acts on the window as a whole: its keys (lib/key-door.ts), menu
// commands, dropped files. No imports of the app's: the key door comes before
// everything else.

import { useSyncExternalStore } from 'react'

let screen: HTMLElement | null = null
const heard = new Set<() => void>()

export const topScreenUp = (): boolean => screen !== null
/** Is `el` part of what is on top? The one question for all that acts for an
 *  element of its own: with no screen up, everything is; else only what is
 *  drawn in the screen. */
export const onTopNow = (el: Element | null | undefined): boolean => screen === null || (!!el && screen.contains(el))

export function setTopScreen(el: HTMLElement | null): void {
  if (el === screen) return
  screen = el
  for (const fn of [...heard]) fn()
}

/** Hear it come and go. */
export function onTopScreen(fn: () => void): () => void {
  heard.add(fn)
  return () => {
    heard.delete(fn)
  }
}

/** Marks the place in the screen for a question that can't wait. */
export const TOP_SCREEN_HOST_ATTR = 'data-top-screen-host'
const host = (): Element | null => screen?.querySelector(`[${TOP_SCREEN_HOST_ATTR}]`) ?? null

/** Where such a question is drawn while the screen stands (null: none does). */
export const useTopScreenHost = (): Element | null => useSyncExternalStore(onTopScreen, host, () => null)
export const useTopScreenUp = (): boolean => useSyncExternalStore(onTopScreen, topScreenUp, () => false)
