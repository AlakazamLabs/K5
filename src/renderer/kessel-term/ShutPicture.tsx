// The grid in a box of its own (TerminalPane `pictureWhenShut`), so that
// while the pane takes no input a clear layer can lie over it without being
// inside the inert part. Off: the grid as it is.

import type { ReactNode } from 'react'

export function ShutPicture({ on, shut, children }: { on: boolean; shut: boolean; children: ReactNode }): ReactNode {
  if (!on) return children
  return (
    <div data-terminal-picture="" style={{ position: 'relative', display: 'flex', flex: 1, minWidth: 0, minHeight: 0 }}>
      {children}
      {/* Hidden from screen readers: a dead button there; they open with Enter on the row. */}
      {shut && <div data-terminal-shut-layer="" aria-hidden="true" style={{ position: 'absolute', inset: 0, zIndex: 1 }} />}
    </div>
  )
}
