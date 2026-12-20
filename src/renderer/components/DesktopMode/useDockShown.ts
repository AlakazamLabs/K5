// Desktop mode: when the dock shows (rules in `lib/desktop-mode/dock-auto-hide.ts`).
// Pinned: always. Otherwise the pointer at the bar's bottom edge, a dock
// menu, or the keyboard chord shows it. The pointer and the chord count only
// while the desktop is on screen (`lib/desktop-mode/on-screen.ts`): under
// Settings, Zen, another page or a dialog the chord goes on as if the mode
// weren't here.

import { useCallback, useEffect, useRef, useState, type RefObject } from 'react'
import { useSettingsStore } from '@/stores/settings'
import { isMacPlatform } from '@/lib/desktop-chrome'
import { atDockEdge, DockAutoHide, dockMotion, isDockToggleChord } from '@/lib/desktop-mode/dock-auto-hide'
import { desktopKeyFree, useDesktopOnScreen } from '@/lib/desktop-mode/on-screen'

const REDUCE = '(prefers-reduced-motion: reduce)'

function prefersReducedMotion(): boolean {
  return typeof window !== 'undefined' && typeof window.matchMedia === 'function' && window.matchMedia(REDUCE).matches
}

/** Reduce motion, live. */
function useReducedMotion(): boolean {
  const [reduced, setReduced] = useState(prefersReducedMotion)
  useEffect(() => {
    if (typeof window.matchMedia !== 'function') return
    const mq = window.matchMedia(REDUCE)
    const on = (): void => setReduced(mq.matches)
    mq.addEventListener?.('change', on)
    return () => mq.removeEventListener?.('change', on)
  }, [])
  return reduced
}

export interface DockShown {
  shown: boolean
  motion: 'slide' | 'none'
  /** A dock menu opened or closed. */
  onMenu(open: boolean): void
  /** Esc in the dock: hide what the keyboard showed, hand focus back. */
  onEscape(): void
  /** Focus left the dock. */
  onBlur(e: React.FocusEvent<HTMLElement>): void
  /** Unpinned under the pointer: stay up until the pointer leaves. */
  keepShown(): void
}

const firstItem = (dock: HTMLElement | null): HTMLElement | null => dock?.querySelector<HTMLElement>('[data-dock-item]') ?? null

export function useDockShown({ pinned, enabled, dockRef }: { pinned: boolean; enabled: boolean; dockRef: RefObject<HTMLElement | null> }): DockShown {
  const [hover, setHover] = useState(false)
  const [byKey, setByKey] = useState(false)
  const byKeyRef = useRef(false)
  byKeyRef.current = byKey
  const [menus, setMenus] = useState(0)
  const menusRef = useRef(0)
  const ctl = useRef<DockAutoHide | null>(null)
  if (!ctl.current) ctl.current = new DockAutoHide(setHover)
  const reduced = useReducedMotion()
  // Where focus was before the chord moved it into the dock.
  const returnTo = useRef<HTMLElement | null>(null)
  const onScreen = useDesktopOnScreen()

  // The pointer: only while unpinned and on screen.
  useEffect(() => {
    const auto = ctl.current!
    if (!enabled || pinned || !onScreen) {
      auto.force(false)
      return
    }
    const keep = (target: EventTarget | null): boolean =>
      menusRef.current > 0 || (!!dockRef.current && target instanceof Node && dockRef.current.contains(target))
    const onMove = (e: PointerEvent): void => {
      const bar = dockRef.current?.closest<HTMLElement>('[data-desktop-bar]')
      if (!bar) return
      const box = bar.getBoundingClientRect()
      auto.pointer(atDockEdge({ x: e.clientX, y: e.clientY, buttons: e.buttons }, box), keep(e.target))
    }
    const onLeave = (): void => auto.leave(menusRef.current > 0)
    window.addEventListener('pointermove', onMove, { passive: true })
    document.documentElement.addEventListener('pointerleave', onLeave)
    return () => {
      window.removeEventListener('pointermove', onMove)
      document.documentElement.removeEventListener('pointerleave', onLeave)
      auto.dispose()
    }
  }, [enabled, pinned, onScreen, dockRef])

  const giveFocusBack = useCallback(() => {
    const dock = dockRef.current
    if (dock && dock.contains(document.activeElement)) {
      const back = returnTo.current
      if (back && back.isConnected) back.focus()
      else (document.activeElement as HTMLElement | null)?.blur()
    }
    returnTo.current = null
  }, [dockRef])

  // The chord: show (and step into) or hide the dock.
  useEffect(() => {
    if (!enabled) return
    const onKey = (e: KeyboardEvent): void => {
      if (e.repeat || !isDockToggleChord(e, useSettingsStore.getState().keybindings, isMacPlatform())) return
      // The bar, not the dock: a hidden dock is inert itself.
      const dock = dockRef.current
      if (!desktopKeyFree(e, dock?.closest('[data-desktop-bar]') ?? dock?.parentElement ?? null)) return
      e.preventDefault()
      e.stopPropagation()
      const inside = !!dock && dock.contains(document.activeElement)
      if (pinned) {
        if (inside) giveFocusBack()
        else {
          returnTo.current = document.activeElement as HTMLElement | null
          firstItem(dock)?.focus()
        }
        return
      }
      if (byKeyRef.current) {
        giveFocusBack()
        setByKey(false)
      } else {
        returnTo.current = document.activeElement as HTMLElement | null
        setByKey(true)
      }
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [enabled, pinned, dockRef, giveFocusBack])

  // Shown by the chord: step into it once it can take focus.
  useEffect(() => {
    if (!byKey) return
    const id = requestAnimationFrame(() => firstItem(dockRef.current)?.focus())
    return () => cancelAnimationFrame(id)
  }, [byKey, dockRef])

  const onMenu = useCallback((open: boolean) => {
    menusRef.current = Math.max(0, menusRef.current + (open ? 1 : -1))
    setMenus(menusRef.current)
  }, [])

  const onEscape = useCallback(() => {
    giveFocusBack()
    setByKey(false)
  }, [giveFocusBack])

  const onBlur = useCallback(
    (e: React.FocusEvent<HTMLElement>) => {
      const next = e.relatedTarget as Node | null
      if (menusRef.current > 0 || (next && dockRef.current?.contains(next))) return
      returnTo.current = null
      setByKey(false)
    },
    [dockRef],
  )

  const keepShown = useCallback(() => ctl.current?.force(true), [])

  return {
    shown: enabled && (pinned || hover || byKey || menus > 0),
    motion: dockMotion(reduced),
    onMenu,
    onEscape,
    onBlur,
    keepShown,
  }
}
