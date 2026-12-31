// Which file viewers on screen hold a text of their own: edited, and not (or
// not yet) the file's. Kept per viewer, as a tab can have several:
//
//   - A viewer that holds one keeps its file: another file opened beside it
//     gets a viewer of its own (stores/tabs.ts).
//   - A tab has unsaved text while any viewer in it does.
//   - Sign out in a browser asks about the files that have (web/sign-out.ts).

import { useLayoutEffect } from 'react'

interface Held {
  tabId: string
  /** It differs from the file. */
  unsaved: boolean
  file: string
}

const held = new Map<string, Held>()

const tabUnsaved = (tabId: string): boolean => [...held.values()].some((h) => h.tabId === tabId && h.unsaved)

/** The files with unsaved text on screen, each once. */
export const unsavedFiles = (): string[] => [...new Set([...held.values()].filter((h) => h.unsaved).map((h) => h.file))]

/** Does this viewer (its item's id) hold a text of its own? */
export function holdsText(itemId: string): boolean {
  return held.has(itemId)
}

/** The viewer of an item list that a file opened there goes into: the one that
 *  holds a text of it already, else one whose file may be replaced; -1: none.
 *  `null`: something else goes there (a file's changes). */
export function viewerFor(items: readonly { id: string; type: string; pinned?: boolean; data: unknown }[], filePath: string | null): number {
  const viewers = items.map((i) => (i.type === 'file-viewer' ? (i.data as { filePath?: string; mode?: string }) : null))
  const same = viewers.findIndex((v, i) => filePath !== null && v?.filePath === filePath && v.mode !== 'diff' && holdsText(items[i].id))
  return same !== -1 ? same : items.findIndex((i, n) => viewers[n] !== null && !i.pinned && !holdsText(i.id))
}

/** A viewer says what it holds. `tell`: the tab's own mark. */
export function useHeldText(itemId: string, tabId: string, now: { edited: boolean; unsaved: boolean; file: string }, tell: (tabId: string, unsaved: boolean) => void): void {
  const { edited, unsaved, file } = now
  useLayoutEffect(() => {
    if (edited) held.set(itemId, { tabId, unsaved, file })
    else held.delete(itemId)
    tell(tabId, tabUnsaved(tabId))
  }, [itemId, tabId, edited, unsaved, file, tell])
  // Closed: the tab may stay, with other viewers. (A tab that is gone, or put
  // aside with its workspace, isn't in the store any more: nothing to tell.)
  useLayoutEffect(
    () => () => {
      if (held.delete(itemId)) tell(tabId, tabUnsaved(tabId))
    },
    [itemId, tabId, tell],
  )
}
