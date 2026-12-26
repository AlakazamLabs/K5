// The top row of the open sidebar, in Home and in the Server view alike: a
// name with its agent count as a small tag right after it, then "…" and «
// (collapse the nav). The row is the shared tab-strip height
// (`TAB_STRIP_HEIGHT`), so its edges line up with the room's tab bar and the
// drawers' strips. Both buttons are the drawers' header icon buttons
// (`DrawerHeaderButton`) in their 'glyph' shape, edge to edge: the full row
// height to click, but hover and focus draw one small shape round the glyph
// (a circle in Glass, a chamfered square in Terminal; globals.css). The name
// truncates before the tag shrinks or the buttons move. Collapsed as
// pictures, "…" travels to the rail's (Layout/picture-flight.ts).
//
// Home's is its current group and the Groups dialog
// (Home/groups/GroupNameHeader.tsx); the Server view's its agents and their
// settings (ServerNavHeader, below).

import { EllipsisIcon } from 'lucide-react'
import { K2_ICON_PX, K2_ICON_STROKE } from '@/components/icons/K2Icons'
import { RailGlyph } from '@/components/Layout/RailButton'
import { DrawerHeaderButton } from '@/components/Layout/DrawerTabBarToggle'
import { DoubleChevron } from './SidebarCollapseButton'
import { TAB_STRIP_HEIGHT } from '@/lib/tab-strip'
import { workingAgents } from '@/lib/agent-retire'
import { useProjectsStore } from '@/stores/projects'
import { useSettingsStore } from '@/stores/settings'
import { useSidebarStore } from '@/stores/sidebar'
import { useSetupNotFinished } from '@/stores/first-run'
import { useTip } from '@/lib/tip'

/** « in the top row. Gone until setup is
 *  finished (every Get started step done or skipped), when ⌘B can't
 *  collapse the nav either. Collapsed, the nav peeks from the window's
 *  edge (EdgePeek) and this is » there, pinning it open, as the Server
 *  view's nav does. */
export function NavCollapseHeaderButton(): React.JSX.Element | null {
  const collapsed = useSidebarStore((s) => s.isCollapsed)
  const toggle = useSidebarStore((s) => s.toggle)
  const setupNotFinished = useSetupNotFinished()
  if (setupNotFinished && !collapsed) return null
  return (
    <DrawerHeaderButton
      label={collapsed ? 'Open workspaces sidebar' : 'Collapse workspaces sidebar'}
      shape="glyph"
      data-nav-collapse=""
      className="-ml-2"
      onClick={() => toggle()}
    >
      <DoubleChevron direction={collapsed ? 'right' : 'left'} className="h-4 w-4" />
    </DrawerHeaderButton>
  )
}

/** The count tag: the nav's count-tag look (the Agents nav's `NavCountTag`,
 *  a plain number) on the theme's tokens, so it reads in light schemes too:
 *  the quiet wash (`--color-wash-2`) under secondary text, a pill in Glass
 *  and a chip cut in Terminal (`data-k2-chamfer="chip"`; the transparent
 *  border keeps the cut's diagonal edge invisible). */
export const GROUP_COUNT_TAG_CLASS =
  'flex-shrink-0 rounded-[var(--radius-pill)] border border-transparent bg-[var(--color-wash-2)] px-1.5 type-hint font-medium leading-4 tabular-nums text-[var(--color-text-secondary)]'

export function NavHeader({
  name,
  count,
  more,
  ...rest
}: {
  name: string
  count: number
  /** The "…" button's name and tip, what it does, and its own attributes. */
  more: { label: string; onClick: () => void } & Record<`data-${string}`, string> & { 'aria-haspopup'?: 'dialog' }
} & Record<`data-${string}`, string>): React.JSX.Element {
  const tip = useTip()
  const { label, onClick, ...moreAttrs } = more
  return (
    <div className={`flex ${TAB_STRIP_HEIGHT} w-full flex-shrink-0 items-stretch gap-2 border-b border-[var(--color-border)] pl-3`} data-nav-header="" {...rest}>
      {/* The label takes the room; the count tag sits right after the name
          and never shrinks, so a long name truncates first. */}
      <span className="flex min-w-0 flex-1 items-center gap-1.5" data-picker-label="">
        <span className="min-w-0 truncate type-heading text-[var(--color-text-primary)]" data-group-name="" data-picker-name="" title={tip(name)}>
          {name}
        </span>
        <span className={GROUP_COUNT_TAG_CLASS} data-k2-chamfer="chip" aria-label={`${count} agents`} data-group-count="" data-picker-count="">
          {count}
        </span>
      </span>
      <DrawerHeaderButton label={label} shape="glyph" data-rail-part="edit" onClick={() => onClick()} {...moreAttrs}>
        <RailGlyph>
          <EllipsisIcon size={K2_ICON_PX} strokeWidth={K2_ICON_STROKE} strokeLinecap="square" strokeLinejoin="miter" aria-hidden="true" focusable="false" />
        </RailGlyph>
      </DrawerHeaderButton>
      <NavCollapseHeaderButton />
    </div>
  )
}

export const SERVER_NAV_NAME = 'Agents'
export const AGENT_SETTINGS_LABEL = 'Agent settings'

/** Settings → Workspaces / Agents of the server this window is on, at its
 *  list. Opened as the cog opens Settings: a page above your role there gives
 *  way to the first one you have. */
export function openAgentSettings(): void {
  useSettingsStore.getState().openSettings('projects')
  useSettingsStore.setState({ projectsPage: 'list' })
}

/** The Server view's top row over the page and with tiles: its agents (not the
 *  retired ones). The list open for good has its own (Sidebar.tsx). */
export function ServerNavHeader(): React.JSX.Element {
  const count = useProjectsStore((s) => workingAgents(s.projects).length)
  return <NavHeader name={SERVER_NAV_NAME} count={count} more={{ label: AGENT_SETTINGS_LABEL, onClick: openAgentSettings, 'data-agent-settings-open': '' }} data-server-nav-header="" />
}
