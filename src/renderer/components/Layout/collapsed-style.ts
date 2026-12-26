// How the collapsed sidebar is shown, in every view: the one place the shell
// (Layout) asks. Two styles, the person's own choice (their profile panel,
// Sidebar), kept on this computer like the collapsed state itself:
//
//   - 'pictures' (the default): a slim rail stays at the left with only the
//     agents' pictures, where they are in the open sidebar; hovering over it
//     slides the whole sidebar out over the page (PicturesRail.tsx).
//   - 'hidden': nothing is drawn at the left and the page starts at the
//     window's edge; the open sidebar peeks in from the edge (EdgePeek.tsx,
//     rules in edge-peek.ts), with a handle there for the keyboard; on
//     touch the bars show "Show sidebar" too.
//
// A window too narrow to spare the rail's width acts as 'hidden'.

import { useEffect, useState } from 'react'
import { create } from 'zustand'
import { cssViewport } from '@/lib/app-zoom'

export type CollapsedStyle = 'pictures' | 'hidden'

export const COLLAPSED_STYLE_STORAGE_KEY = 'k2.collapsedSidebar.v1'

/** Under this window width (CSS px, so the app zoom counts) the page needs
 *  the rail's width. The desktop app's own least window is wider at 100%. */
export const PICTURES_MIN_WINDOW_PX = 640

/** A stored value: anything but 'hidden' is the default. */
export function parseCollapsedStyle(v: unknown): CollapsedStyle {
  return v === 'hidden' ? 'hidden' : 'pictures'
}

function read(): CollapsedStyle {
  try {
    return parseCollapsedStyle(globalThis.localStorage?.getItem(COLLAPSED_STYLE_STORAGE_KEY))
  } catch {
    return 'pictures'
  }
}

interface CollapsedStyleState {
  style: CollapsedStyle
  setStyle(style: CollapsedStyle): void
}

/** The choice itself (Settings draws it; the shell asks useCollapsedStyle). */
export const useCollapsedStyleStore = create<CollapsedStyleState>((set) => ({
  style: read(),
  setStyle: (style) => {
    try {
      globalThis.localStorage?.setItem(COLLAPSED_STYLE_STORAGE_KEY, style)
    } catch {
      /* kept in memory */
    }
    set({ style })
  },
}))

// Another window on this computer changed the choice.
if (typeof window !== 'undefined') {
  window.addEventListener('storage', (e) => {
    if (e.key === COLLAPSED_STYLE_STORAGE_KEY || e.key === null) useCollapsedStyleStore.setState({ style: read() })
  })
}

/** What the choice draws in a window this wide. */
export function collapsedStyleFor(style: CollapsedStyle, windowWidth: number): CollapsedStyle {
  return windowWidth > 0 && windowWidth < PICTURES_MIN_WINDOW_PX ? 'hidden' : style
}

/** The collapsed sidebar's style for this window. */
export function useCollapsedStyle(): CollapsedStyle {
  const style = useCollapsedStyleStore((s) => s.style)
  const [width, setWidth] = useState(() => cssViewport().width)
  useEffect(() => {
    const read = (): void => setWidth(cssViewport().width)
    read()
    window.addEventListener('resize', read)
    // The app zoom is <html>'s style.
    const mo = typeof MutationObserver === 'undefined' ? null : new MutationObserver(read)
    mo?.observe(document.documentElement, { attributes: true, attributeFilter: ['style'] })
    return () => {
      window.removeEventListener('resize', read)
      mo?.disconnect()
    }
  }, [])
  return collapsedStyleFor(style, width)
}

/** Collapsed in this style, the sidebar draws nothing at the left and peeks
 *  from the edge (the bars' "Show sidebar" shows then). */
export function collapsedHidesSidebar(style: CollapsedStyle): boolean {
  return style === 'hidden'
}
