// Where a kept chat is in the page, and how it comes and goes without the page being laid out again.
//
// Taking a chat out of one element and putting it in another makes the browser throw its boxes away and work out every
// message of its Thread again: 40 to 60 ms out and the same in, in the Mac app's engine. So the chats stay where they
// are, on top of each other in one layer under the first column's tabs (the stage), and only one is in the window. The
// others are moved out of it with a transform, which lays nothing out.
//
//   - A chat's size is in px and its own: the size it last had on screen. Parked, it isn't laid out when the column
//     changes for another agent (a split column), and coming back it is as it was.
//   - While one chat is on screen and the column is resized, the parked ones that had its size follow once it has
//     settled, one at a time.
//   - A page that hides the whole room (Settings, Home) would lay all of them out again when it goes: the parked ones
//     are switched off meanwhile and come back one at a time, after the page has painted.
//   - Out of sight a chat takes no cursor and no input (lib/off-window-chat.ts).
//   - A Chat that isn't alone in its tab (split panes), or a Design tab's column, is drawn in its own place (the slot)
//     as before; with no stage, in the hidden host.

import { markHolders } from '@/lib/dialog-keys'
import { PARKED_ATTR } from '@/lib/off-window-chat'
import { switchedChatShown } from '@/lib/workspace-switch-focus'

const AWAY = 'translateX(-20000px)'
const SETTLE_MS = 250
const ONE_EVERY_MS = 60
/** A hidden window gets no frames. */
const NO_FRAME_MS = 120

interface Size { width: number; height: number }

/** What a chat on the stage says about itself, as the pane it stands for does: a toast finds its host by it, a dragged
 *  tab its pane, and the Sessions dock the body it measures. */
const STANDS_FOR = ['data-toast-host', 'data-pane-group-id', 'data-pane-solo', 'data-pane-item-id', 'data-tab-id'] as const

/** The slot fills the stage: the Chat tab of the stage's column, its only pane. */
function fillsStage(slot: HTMLElement, stage: HTMLElement): boolean {
  return slot.dataset.pinnedChatSlotKind === 'chat' && !!stage.parentElement?.contains(slot) && !!slot.closest('[data-pane-solo]')
}

function standFor(el: HTMLElement, slot: HTMLElement | null): void {
  for (const name of STANDS_FOR) {
    const value = slot?.closest(`[${name}]`)?.getAttribute(name) ?? null
    if (value === el.getAttribute(name)) continue
    if (value === null) el.removeAttribute(name)
    else el.setAttribute(name, value)
  }
}

export class PinnedChatPlaces {
  private readonly parked = new Set<HTMLElement>()
  private shown: HTMLElement | null = null
  private size: Size | null = null
  /** The parked chats that follow the resize going on: those that had the stage's size when it began. */
  private following: Set<HTMLElement> | null = null
  private hidden = false
  private timer: ReturnType<typeof setTimeout> | null = null

  constructor(private readonly stage: HTMLElement | null) {}

  /** Follow the stage's size. Returns the stop. */
  follow(): () => void {
    if (!this.stage) return () => {}
    const observer = new ResizeObserver((entries) => {
      const r = entries[entries.length - 1]?.contentRect
      if (r) this.resized({ width: r.width, height: r.height })
    })
    observer.observe(this.stage)
    return () => {
      observer.disconnect()
      this.stopTimer()
    }
  }

  /** Put `el` where it belongs. `slot`: its place in the tabs, null while its agent isn't open. */
  place(el: HTMLElement, at: { slot: HTMLElement | null; visible: boolean; hiddenHost: HTMLElement | null }): void {
    const stage = this.stage
    const onStage = stage !== null && (at.slot === null || fillsStage(at.slot, stage))
    const host = onStage ? stage : (at.slot ?? at.hiddenHost)
    if (!host) return
    if (el.parentElement !== host) {
      host.appendChild(el)
      markHolders()
    }
    if (!onStage) {
      this.leave(el)
      Object.assign(el.style, { position: '', left: '', top: '', transform: '', pointerEvents: '', display: '', width: '100%', height: '100%' })
      this.reach(el)
      standFor(el, null)
      return
    }
    el.style.position = 'absolute'
    el.style.left = '0'
    el.style.top = '0'
    // The stage takes no clicks; its chats do. Set once: every element in the chat inherits it, so changing it as a
    // chat comes and goes works out their styles again (about 20 ms).
    el.style.pointerEvents = 'auto'
    if (at.visible) this.show(el, at.slot)
    else this.park(el)
  }

  /** The chat is gone for good. */
  leave(el: HTMLElement): void {
    this.parked.delete(el)
    if (this.shown === el) this.shown = null
  }

  private show(el: HTMLElement, slot: HTMLElement | null): void {
    this.parked.delete(el)
    this.shown = el
    this.reach(el)
    standFor(el, slot)
    el.style.display = ''
    el.style.transform = ''
    // The stage may be another size for this agent (split columns). Asked before anything is written for it: the page
    // is laid out already, or has to be.
    const now = this.measure()
    if (now) {
      this.size = now
      this.setSize(el, now)
    } else if (!el.style.width.endsWith('px')) {
      el.style.width = el.style.height = '100%'
    }
    markHolders()
    switchedChatShown()
  }

  private park(el: HTMLElement): void {
    if (this.parked.has(el)) return
    this.parked.add(el)
    if (this.shown === el) this.shown = null
    el.setAttribute(PARKED_ATTR, '')
    // What it stands for stays said (`aria-hidden` keeps it out of every search for something on screen): it is the
    // same pane next time, and changing it has styles worked out again.
    el.setAttribute('aria-hidden', 'true')
    el.style.transform = AWAY
    this.putOutOfReach(el)
    if (!el.style.width.endsWith('px')) this.setSize(el, this.size)
    if (this.hidden) el.style.display = 'none'
    markHolders()
  }

  private reach(el: HTMLElement): void {
    el.removeAttribute(PARKED_ATTR)
    el.removeAttribute('aria-hidden')
    el.removeAttribute('inert')
  }

  /** Nothing in a parked chat keeps the cursor or gets a key. The gate (off-window-chat.ts) holds from this moment;
   *  `inert`, for Tab and VoiceOver, follows the frame. */
  private putOutOfReach(el: HTMLElement): void {
    // After this event: a chat coming into view takes the cursor straight from this one. Before any other key.
    queueMicrotask(() => {
      const active = document.activeElement
      if (active instanceof HTMLElement && this.parked.has(el) && el.contains(active)) active.blur()
    })
    let done = false
    const go = (): void => {
      if (done) return
      done = true
      if (this.parked.has(el)) el.setAttribute('inert', '')
    }
    requestAnimationFrame(() => setTimeout(go, 0))
    setTimeout(go, NO_FRAME_MS)
  }

  private measure(): Size | null {
    if (!this.stage) return null
    const style = getComputedStyle(this.stage)
    const width = parseFloat(style.width)
    const height = parseFloat(style.height)
    return width > 0 && height > 0 ? { width, height } : null
  }

  private setSize(el: HTMLElement, size: Size | null): void {
    if (!size) return
    const width = `${size.width}px`
    const height = `${size.height}px`
    if (el.style.width !== width) el.style.width = width
    if (el.style.height !== height) el.style.height = height
  }

  private resized(size: Size): void {
    if (size.width <= 0 || size.height <= 0) {
      this.hidden = true
      this.stopTimer()
      for (const el of this.parked) el.style.display = 'none'
      return
    }
    const was = this.size
    this.size = size
    if (this.shown) this.setSize(this.shown, size)
    const back = this.hidden
    this.hidden = false
    const changed = !!was && (Math.abs(was.width - size.width) > 0.1 || Math.abs(was.height - size.height) > 0.1)
    if (!back && !changed) return
    // Once, as the drag begins: some have changed already by its last step.
    this.following ??= new Set(was ? [...this.parked].filter((el) => el.style.width === `${was.width}px` && el.style.height === `${was.height}px`) : [])
    this.later()
  }

  /** Bring the parked chats up to date, one at a time, once things are quiet. */
  private later(): void {
    this.stopTimer()
    const queue = [...this.parked]
    const next = (): void => {
      this.timer = null
      const el = queue.shift()
      if (!el) return
      if (this.parked.has(el) && el.isConnected) {
        if (el.style.display === 'none') el.style.display = ''
        if (this.following?.has(el)) this.setSize(el, this.size)
      }
      if (queue.length) this.timer = setTimeout(next, ONE_EVERY_MS)
      else this.following = null
    }
    this.timer = setTimeout(next, SETTLE_MS)
  }

  private stopTimer(): void {
    if (this.timer) clearTimeout(this.timer)
    this.timer = null
  }
}
