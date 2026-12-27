// The room the + panel's browser test page hands the panel: exactly what the
// panel itself reads of a room (`PanelRoom`), each the same on every read.
// The panel reads its room only through that type, so reading more makes
// `PanelRoom` grow and this stub fail the type check. What the panel hands
// the whole room to (making files, opening tabs, the git probe) is replaced
// on the page by the stubs in plus-menu-panel.checks.ts.

import type { PanelRoom } from './PlusMenuPanel'

export const testRoom = {
  scope: { connectionKey: 'local' },
  tabs: { subscribe: () => () => {} },
  roomId: () => 'primary',
} satisfies PanelRoom
