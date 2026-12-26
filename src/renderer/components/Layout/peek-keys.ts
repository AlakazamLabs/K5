// The keys for the sidebar over a live Browser page (EdgePeek and
// PicturesRail). A Browser page is a native view: while it has the window's
// keyboard, Esc and typing go to it, never to K5's page, and focusing an
// element of K5's page doesn't take the keyboard back. So:
//   - A sidebar that only slid out because the pointer rested there takes
//     nothing: somebody typing in the page goes on typing there.
//   - Once it is used (pressed anywhere in it, or keyboard focus in it), K5's
//     page takes the window's keyboard, once per opening, so its search
//     field, its rows, » and Esc get the keys.
//   - When it closes the keys stay with K5's page; a click into the Browser
//     page gives them back to it. (There is no native way yet to hand them
//     back by themselves.)

import { invoke } from '@tauri-apps/api/core'

/** K5's own page becomes the window's first responder (on macOS; elsewhere
 *  the call just answers yes). */
export type TakeKeys = () => Promise<boolean>

const takeWindowKeys: TakeKeys = () => invoke<boolean>('ui_webview_make_first_responder').then((yes) => yes === true)

/** One opening of the sidebar: `used` takes the keys the first time only. */
export class PeekKeys {
  private taken = false

  constructor(private readonly take: TakeKeys = takeWindowKeys) {}

  /** It was pressed, or keyboard focus came into it. */
  used(): void {
    if (this.taken) return
    this.taken = true
    void this.take().then(
      (yes) => {
        if (!yes) this.taken = false
      },
      () => {
        // Not taken (no native window: the browser build). Ask again next time.
        this.taken = false
      },
    )
  }

  /** It closed: the next opening asks again. */
  closed(): void {
    this.taken = false
  }
}

/** Focus that shows its ring: the keyboard's. Unknown to the engine: yes. */
export function keyboardFocus(el: EventTarget | null): boolean {
  if (!(el instanceof Element)) return false
  try {
    return el.matches(':focus-visible')
  } catch {
    return true
  }
}
