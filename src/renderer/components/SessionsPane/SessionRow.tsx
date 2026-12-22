// One session's row, shared by the floating pane and the tray. Its picture:
// Primary shows the workspace agent's own face (the Thread header's picture,
// drawn by `picture`); every other row shows its AI tool's icon (the presets'
// icons). The pane's row has two lines, every row the same: line 1 is the
// name (Primary's is its agent's own name), as wide as the row allows, its
// unread dot, and at the right only the state's mark (the nav's glyph; idle,
// asleep and ended have none). Line 2 is the model as people say it ("Opus
// 5.5") at the left and the state's word at the right, with how long it has
// worked ("Working 1h", "Idle 4d", "Needs you"), never what it is doing. No
// letter avatars, no visible tool name (screen readers hear it: the icon is
// hidden from them), no preview line, no pin. Screen readers hear the name,
// the tool, the state and its time, then the model.
// The pane's row shows ⋯ on hover or focus in the mark's place; the word
// stays. The tray's row is the phone's: name, a state line, a tick on the one
// shown.

import type { ReactNode } from 'react'
import { EllipsisIcon, CheckIcon } from 'lucide-react'
import { StatusGlyph, WorkingGrid } from '@/components/AgentStatus/StatusGlyphs'
import AgentIcon from '@/components/AgentIcon/AgentIcon'
import type { SessionItem, SessionState } from '@/lib/sessions-model'
import { harnessLabel } from '@/lib/pinned-harness'
import { useTip } from '@/lib/tip'
import { MiddleName } from './middleName'

/** Draws the Primary agent's picture at `size` px. */
export type SessionPictureOf = (size: number) => ReactNode

/** The pane's picture slot and the tool icon inside it, px. */
export const SESSION_PICTURE_PX = 26
export const SESSION_TOOL_ICON_PX = 18

export function SessionAvatar({
  item,
  picture,
  size = SESSION_PICTURE_PX,
  iconSize = SESSION_TOOL_ICON_PX,
}: {
  item: SessionItem
  picture?: SessionPictureOf
  size?: number
  iconSize?: number
}): React.JSX.Element {
  if (item.kind === 'primary' && picture) {
    return (
      <span data-session-avatar="" data-session-picture="agent" data-k2-chamfer="chip" aria-hidden="true">
        {picture(size)}
      </span>
    )
  }
  return (
    <span data-session-avatar="" data-session-picture="tool" aria-hidden="true">
      <AgentIcon agent={item.tool ?? ''} size={iconSize} />
    </span>
  )
}

/** The AI tool's name for screen readers only, on rows that show its icon
 *  (the icon itself is hidden from them). Never drawn. */
export function ToolName({ item }: { item: SessionItem }): React.JSX.Element | null {
  if (item.kind === 'primary' || !item.tool) return null
  const label = harnessLabel(item.tool)
  // A session with no name of its own is already called by its tool's name.
  if (label.trim().toLowerCase() === item.name.trim().toLowerCase()) return null
  return (
    <span className="sr-only" data-session-tool-name="">
      {`, ${label}`}
    </span>
  )
}

/** The unread dot, and beside it the waiting marker: a choice / secret
 *  card in its Thread waiting on the person, the needs-you amber dot every
 *  unread badge draws for one (`UnreadBadge`). A card is never Needs you's
 *  triangle: that is the daemon's activity, as on every agent row. */
export function UnreadDot({ item }: { item: SessionItem }): React.JSX.Element | null {
  if (item.unread <= 0 && item.waitingCards <= 0) return null
  return (
    <>
      {item.waitingCards > 0 ? (
        <span data-session-waiting={item.waitingCards} role="img" aria-label={`${item.waitingCards} waiting on you`} />
      ) : null}
      {item.unread > 0 ? (
        <span data-session-unread="" data-muted={item.unreadMuted ? '' : undefined} role="img" aria-label="Unread" />
      ) : null}
    </>
  )
}

/** The states the tray shows the nav's glyph for (the rest get its dot). */
const TRAY_GLYPH: ReadonlySet<SessionState> = new Set(['needs-you', 'monitoring', 'no-update', 'failed'])

/** The state's glyph, as the nav draws it (nothing for idle, asleep and
 *  ended: their word is enough). */
export function StateMark({ item }: { item: SessionItem }): React.JSX.Element | null {
  const glyph =
    item.state === 'needs-you' ? (
      <StatusGlyph status="needs-you" size={12} />
    ) : item.state === 'working' ? (
      <WorkingGrid size={12} />
    ) : item.state === 'monitoring' || item.state === 'no-update' || item.state === 'failed' ? (
      <StatusGlyph status={item.state} size={12} />
    ) : null
  return glyph ? (
    <span data-session-glyph={item.state} aria-hidden="true">
      {glyph}
    </span>
  ) : null
}

export function SessionRow({
  id,
  item,
  picture,
  selected,
  active,
  menuOpen,
  onPick,
  onMenu,
}: {
  id: string
  item: SessionItem
  picture?: SessionPictureOf
  selected: boolean
  active: boolean
  menuOpen: boolean
  onPick: (item: SessionItem) => void
  onMenu: (item: SessionItem) => void
}): React.JSX.Element {
  const tip = useTip()
  return (
    <div
      id={id}
      role="option"
      aria-selected={selected}
      data-session-row=""
      data-session={item.agentName}
      data-kind={item.kind}
      data-state={item.state}
      data-active={active ? '' : undefined}
      data-menu-open={menuOpen ? '' : undefined}
      onClick={() => onPick(item)}
      onContextMenu={(e) => {
        e.preventDefault()
        onMenu(item)
      }}
    >
      <SessionAvatar item={item} picture={picture} />
      <div data-session-text="">
        <div data-session-l1="">
          <span data-session-name="" title={tip(item.name)}>
            <MiddleName name={item.name} />
          </span>
          <ToolName item={item} />
          <UnreadDot item={item} />
          <StateMark item={item} />
          <button
            type="button"
            tabIndex={-1}
            data-session-more=""
            data-k2-chamfer="chip"
            aria-label={`More for ${item.name}`}
            onClick={(e) => {
              e.stopPropagation()
              onMenu(item)
            }}
          >
            <EllipsisIcon size={14} aria-hidden="true" />
          </button>
        </div>
        {/* The state comes first for screen readers (name, tool, state, time,
            then the model); the stylesheet draws the model at the left. */}
        <p data-session-l2="">
          <span data-session-state={item.state}>
            {item.stateText}
            {item.age ? (
              <>
                {' '}
                <span data-session-age="" title={tip(`${item.stateText} for ${item.age}`)}>
                  <span className="sr-only">for </span>
                  {item.age}
                </span>
              </>
            ) : null}
          </span>
          {item.detail ? (
            <span data-session-model="" title={tip(item.detail)}>
              {item.detail}
            </span>
          ) : null}
        </p>
      </div>
    </div>
  )
}

export function TrayRow({
  id,
  item,
  picture,
  selected,
  active,
  onPick,
  onMenu,
}: {
  id: string
  item: SessionItem
  picture?: SessionPictureOf
  selected: boolean
  active: boolean
  onPick: (item: SessionItem) => void
  onMenu: (item: SessionItem) => void
}): React.JSX.Element {
  const tip = useTip()
  // The phone's dot for working and the quiet states; the nav's glyph for
  // any state that wants a look (needs you, no update, failed, monitoring).
  const glyph = TRAY_GLYPH.has(item.state)
  return (
    <div
      id={id}
      role="option"
      aria-selected={selected}
      data-tray-row=""
      data-session={item.agentName}
      data-active={active ? '' : undefined}
      onClick={() => onPick(item)}
      onContextMenu={(e) => {
        e.preventDefault()
        onMenu(item)
      }}
    >
      <SessionAvatar item={item} picture={picture} size={24} iconSize={16} />
      <span data-tray-text="">
        <span data-tray-name="">
          <span data-tray-label="" title={tip(item.name)}>
            <MiddleName name={item.name} />
          </span>
          <ToolName item={item} />
          <UnreadDot item={item} />
        </span>
        <span data-tray-state={item.state}>
          {glyph ? <StateMark item={item} /> : <i aria-hidden="true" />}
          {item.stateText}
        </span>
      </span>
      {selected ? (
        <span data-tray-tick="">
          <CheckIcon size={14} strokeWidth={2.5} aria-hidden="true" />
        </span>
      ) : null}
    </div>
  )
}
