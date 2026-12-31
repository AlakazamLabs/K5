import { Button } from '@/components/ui/Button'
import { TERMINAL_ENGINE_NAME } from '@/lib/brand-copy'
import type { StartAgain } from './spawnRefusal'

/** Re-exported for TerminalPane's own label (one import line there). */
export { TERMINAL_ENGINE_NAME }
/**
 * TerminalPane's two non-grid states, kept out of the pane's own file.
 *
 * - `TerminalHeldLabel`: the pane's spawn is held (`holdSpawn`, the pinned
 *   Chat's first ensure). Drawn inside the grid, so the grid itself (and its
 *   measure for the spawn) is the same element when the hold lifts.
 * - `TerminalErrorBox`: a failed spawn or attach. A view that shows the
 *   Thread keeps it and puts this in the terminal's place; a terminal-only
 *   view shows just this, as it always has. With `again` the tab's model
 *   ended and the daemon knows which one it was: one button starts it here.
 */

export function TerminalHeldLabel({ text = 'Loading session…' }: { text?: string }): React.JSX.Element {
  return (
    <div
      data-testid="terminal-pane-held"
      className="text-xs text-[var(--color-text-muted)]"
      style={{
        position: 'absolute',
        inset: 0,
        display: 'flex',
        alignItems: 'center',
        justifyContent: 'center',
        fontFamily: 'var(--font-sans, inherit)',
        whiteSpace: 'normal',
        background: 'var(--color-bg)',
        zIndex: 2,
        pointerEvents: 'none',
      }}
    >
      {text}
    </div>
  )
}

export function TerminalErrorBox({
  message,
  again,
  onStartAgain,
  onRetry,
}: {
  message: string
  again?: StartAgain | null
  onStartAgain?: (again: StartAgain) => void
  /** It was only not started: the same start once more. */
  onRetry?: () => void
}): React.JSX.Element {
  if (onRetry) {
    return (
      <div data-testid="terminal-pane-error" className="p-4 space-y-3 type-row text-[var(--color-text-primary)]">
        <p>{message}</p>
        <Button onClick={onRetry}>Start it again</Button>
      </div>
    )
  }
  if (again && onStartAgain) {
    return (
      <div data-testid="terminal-pane-error" className="p-4 space-y-3 type-row text-[var(--color-text-primary)]">
        <p>{message}</p>
        <Button onClick={() => onStartAgain(again)}>Start a new one</Button>
      </div>
    )
  }
  return (
    <div
      data-testid="terminal-pane-error"
      style={{
        padding: 16,
        color: 'var(--color-status-error-text)',
        fontFamily: 'monospace',
        fontSize: 12,
        whiteSpace: 'pre-wrap',
      }}
    >
      {TERMINAL_ENGINE_NAME}: {message}
    </div>
  )
}
