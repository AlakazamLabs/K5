// What the + panel's browser test page hands the panel: exactly what the
// panel itself reads of its room (`PanelRoom`: nothing) and of the opening's
// press (`PanelPress`), each the same on every read. The panel reads them
// only through those types, so reading more makes them grow and these stubs
// fail the type check. What the panel hands the whole room and press to
// (making files, opening tabs, the git probe) is replaced on the page by
// the stubs in plus-menu-panel.checks.ts.

import type { PanelPress, PanelRoom } from './PlusMenuPanel'

export const testRoom = {} satisfies PanelRoom

export const testPress = {
  gone: () => null,
  onGone: () => () => {},
} satisfies PanelPress
