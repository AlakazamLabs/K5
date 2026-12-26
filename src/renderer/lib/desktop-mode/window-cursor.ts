// Where the pointer really is, in window px, asked of the app (not guessed
// from the page's last pointer event: over the window's native buttons, or
// once it has left the window, the page hears nothing). On macOS the app
// gives the pointer in screen pixels at the primary display's scale, and
// the window's content origin at the window's own scale (they differ with
// a second display of another density): each is turned back into points
// with its own scale. Any failure, or no answer within
// CURSOR_ASK_TIMEOUT_MS: null. Asked on macOS only.

import { cursorPosition, getCurrentWindow, primaryMonitor } from '@tauri-apps/api/window'

export const CURSOR_ASK_TIMEOUT_MS = 300

export interface CursorInWindow {
  /** The pointer, window px from the content's top left (may be outside). */
  x: number
  y: number
}

export async function cursorInWindow(): Promise<CursorInWindow | null> {
  let timer: ReturnType<typeof setTimeout> | undefined
  const late = new Promise<null>((res) => {
    timer = setTimeout(() => res(null), CURSOR_ASK_TIMEOUT_MS)
  })
  const ask = (async (): Promise<CursorInWindow | null> => {
    const win = getCurrentWindow()
    const [c, at, scale, primary] = await Promise.all([cursorPosition(), win.innerPosition(), win.scaleFactor(), primaryMonitor()])
    const cs = primary?.scaleFactor ?? scale
    if (!(scale > 0) || !(cs > 0)) return null
    return { x: c.x / cs - at.x / scale, y: c.y / cs - at.y / scale }
  })().catch(() => null)
  try {
    return await Promise.race([ask, late])
  } finally {
    clearTimeout(timer)
  }
}
