// Home groups: the Home nav's top row: the current group's name and agent
// count, "…" (the Groups dialog on this group) and « (Sidebar/NavHeader.tsx,
// which the Server view's sidebar has too). Plain text, not a menu: switching
// is the bar, the swipe and ⌥⌘1–9. Presentational (`useHomeGroups` wires it).

import { NavHeader } from '@/components/Sidebar/NavHeader'

export interface GroupNameHeaderProps {
  name: string
  icon: string | null
  /** The group's 0-based position. */
  index: number
  count: number
  /** Open the Groups dialog on this group. */
  onEdit(): void
}

export default function GroupNameHeader({ name, count, onEdit }: GroupNameHeaderProps): React.JSX.Element {
  return <NavHeader name={name} count={count} more={{ label: `Edit groups (${name})`, onClick: onEdit, 'aria-haspopup': 'dialog', 'data-group-edit-open': '' }} data-group-name-header="" />
}
