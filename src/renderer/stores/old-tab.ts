// A saved tab of the older terminal kind can't run inside its workspace's
// folder fence: the daemon refuses it (`fence_needs_new_tab`) and the tab
// goes on as one of the current kind, which starts fenced.

import type { Tab, TabsStore } from './tabs'

/** Did the daemon refuse this terminal because only a new kind of tab can
 *  start there? */
export function needsNewTab(err: unknown): boolean {
  return (err as { code?: unknown } | null)?.code === 'fence_needs_new_tab'
}

/** Turn the terminal item `itemId` into the current kind, where it is: its
 *  id, folder and command stay, and the layout saves the kind. */
export function reopenAsNewKind(store: TabsStore, itemId: string): void {
  const stamp = (tab: Tab): Tab => {
    const found = [...tab.paneGroups].find(([, pg]) => pg.items.some((i) => i.id === itemId && i.type === 'terminal'))
    if (!found) return tab
    const [id, pg] = found
    const items = pg.items.map((i) => (i.id === itemId && i.type === 'terminal' ? { ...i, data: { ...i.data, renderer: 'kessel' as const } } : i))
    return { ...tab, paneGroups: new Map(tab.paneGroups).set(id, { ...pg, items }) }
  }
  store.setState((s) => ({
    tabs: s.tabs.map(stamp),
    extraGroups: s.extraGroups.map((g) => ({ ...g, tabs: g.tabs.map(stamp) })),
  }))
}
