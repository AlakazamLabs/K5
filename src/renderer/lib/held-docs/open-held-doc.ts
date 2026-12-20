// Open a doc from the held-docs list: the same door as a person's file open
// (the Files drawer's plain click, a Thread file link), `openFileAsTab`.
//   - No tab yet: the tab joins the workspace's shared layout, in the focused
//     column, selected. Selection and the focused column are this window's
//     own (the shared layout carries only structure), so nobody else's view
//     moves.
//   - A tab already: that tab is shown, in its column.
// The file tab joins the live doc as any file tab does: no join step here.

import type { Room } from '@/stores/room'
import { docAbsPath } from './held-docs'

export function openHeldDoc(room: Pick<Room, 'tabs'>, root: string, rel: string): void {
  room.tabs.getState().openFileAsTab(docAbsPath(root, rel))
}
