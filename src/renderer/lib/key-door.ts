// One door for the window's keys. Anything that listens for keys on `window`
// or `document` goes through here, whenever it is added: while a screen stands
// on top of the window (lib/top-screen.ts) such a listener hears nothing,
// unless it belongs to what is on top (`onTopOfScreen`). The keys themselves
// go on to the field that has the cursor, and what is drawn in the screen
// (React's handlers there) works as ever.
//
// Listeners in the capture phase run on the way down to the field, so an event
// can't be kept from them and still reach it: the door is where they are
// added, not an event listener of its own.
//
// Imported by index.tsx before the app.

import { onTopNow, topScreenUp } from './top-screen'

/** What a key press, and what it types, arrives as. */
export const KEY_EVENTS: ReadonlySet<string> = new Set(['keydown', 'keypress', 'keyup', 'beforeinput', 'paste', 'cut', 'copy'])
/** Let go while the screen stands, they are let go under it too. */
const MODIFIERS = new Set(['Shift', 'Control', 'Alt', 'Meta', 'AltGraph'])

const actsFor = new WeakMap<object, () => Element | null | undefined>()

/** `listener` acts for the element `mine` gives: it hears keys while that is
 *  part of what stands on top, asked anew for every key. */
export function onTopOfScreen<T extends object>(listener: T, mine: () => Element | null | undefined): T {
  actsFor.set(listener, mine)
  return listener
}

const belongs = (listener: object): boolean => {
  const mine = actsFor.get(listener)
  return mine !== undefined && onTopNow(mine())
}
const waits = (e: Event, listener: object): boolean =>
  topScreenUp() && !belongs(listener) && !(e.type === 'keyup' && MODIFIERS.has((e as KeyboardEvent).key))

type Listener = EventListenerOrEventListenerObject
type Options = boolean | AddEventListenerOptions | null | undefined

function guard(target: EventTarget): void {
  const add = target.addEventListener.bind(target)
  const remove = target.removeEventListener.bind(target)
  /** What stands for a listener, by what it was added for. */
  const made = new WeakMap<object, Map<string, EventListener>>()
  const place = (type: string, options: Options): string => `${type}|${typeof options === 'object' ? options?.capture === true : options === true}`
  target.addEventListener = (type: string, listener: Listener | null, options?: Options): void => {
    if (!listener || !KEY_EVENTS.has(type)) return add(type, listener, options ?? undefined)
    const at = place(type, options)
    const doors = made.get(listener) ?? new Map<string, EventListener>()
    made.set(listener, doors)
    // Once means once heard: kept from it, it is still to come.
    const { once, ...rest } = typeof options === 'object' ? (options ?? { once: false }) : { once: false, capture: options }
    const door: EventListener =
      doors.get(at) ??
      ((e) => {
        if (waits(e, listener)) return
        if (once) target.removeEventListener(type, listener, rest)
        if (typeof listener === 'function') listener.call(target, e)
        else listener.handleEvent(e)
      })
    if (rest.signal?.aborted) return
    doors.set(at, door)
    rest.signal?.addEventListener('abort', () => doors.get(at) === door && doors.delete(at), { once: true })
    add(type, door, rest)
  }
  target.removeEventListener = (type: string, listener: Listener | null, options?: boolean | EventListenerOptions | null): void => {
    if (!listener || !KEY_EVENTS.has(type)) return remove(type, listener, options ?? undefined)
    const at = place(type, options)
    const door = made.get(listener)?.get(at)
    if (door) made.get(listener)!.delete(at)
    remove(type, door ?? listener, options ?? undefined)
  }
}

if (typeof window !== 'undefined') guard(window)
if (typeof document !== 'undefined') guard(document)
