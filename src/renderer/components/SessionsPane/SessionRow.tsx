// One session's row, shared by the floating pane and the tray. Its picture:
// Primary shows the workspace agent's own face (the Thread header's picture,
// drawn by `picture`); every other row shows its AI tool's icon (the presets'
// icons). Then its name (Primary with the pin), its unread dot and state,
// and a second line with the model as people say it ("Opus 5.5") and, while
// it works, for how long. No letter avatars, no tool name, no preview line.
// The pane's row shows ⋯ on hover or focus in the state's place; the tray's
// row is the phone's: name, a state line, a tick on the one shown.

import type { ReactNode } from 'react'
import { EllipsisIcon, CheckIcon } from 'lucide-react'
import { PinIcon } from '@/components/icons/K2Icons'
import { StatusGlyph, WorkingGrid } from '@/components/AgentStatus/StatusGlyphs'
import AgentIcon from '@/components/AgentIcon/AgentIcon'
import type { SessionItem } from '@/lib/sessions-model'
import { useTip } from '@/lib/tip'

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

function StateMark({ item }: { item: SessionItem }): React.JSX.Element | null {
  if (item.state === 'needs-you') return <StatusGlyph status="needs-you" size={12} />
  if (item.state === 'working') return <WorkingGrid size={12} />
  return null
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
            {item.name}
          </span>
          {item.kind === 'primary' ? (
            <span data-session-pin="" title={tip("The workspace's primary session")}>
              <PinIcon size={11} />
            </span>
          ) : null}
          {item.unread > 0 ? (
            <span data-session-unread="" data-muted={item.unreadMuted ? '' : undefined} role="img" aria-label="Unread" />
          ) : null}
          <span data-session-state={item.state}>
            <StateMark item={item} />
            {item.stateText}
          </span>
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
        {item.detail || item.age ? (
          <p data-session-l2="">
            <span data-session-model="">{item.detail}</span>
            {item.age ? (
              <span data-session-age="" title={tip(`Working for ${item.age}`)}>
                {item.age}
              </span>
            ) : null}
          </p>
        ) : null}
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
  const state = item.state === 'needs-you' || item.state === 'working' ? item.state : 'idle'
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
          {item.name}
          {item.kind === 'primary' ? (
            <span data-session-pin="">
              <PinIcon size={11} />
            </span>
          ) : null}
          {item.unread > 0 ? (
            <span data-session-unread="" data-muted={item.unreadMuted ? '' : undefined} role="img" aria-label="Unread" />
          ) : null}
        </span>
        <span data-tray-state={state}>
          {state === 'needs-you' ? (
            <span data-tray-glyph="" aria-hidden="true">
              <StatusGlyph status="needs-you" size={12} />
            </span>
          ) : (
            <i aria-hidden="true" />
          )}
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
