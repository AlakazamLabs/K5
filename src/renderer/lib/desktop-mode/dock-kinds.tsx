// Desktop mode: each dock app's name and glyph. The room's kinds reuse the
// tab strip's feature glyphs (`FEATURE_ICONS`), so a kind looks the same in
// the dock as on its tab; the drawer apps use the drawers' own glyphs.

import { FEATURE_ICONS } from '@/components/icons/feature-icons'
import {
  AgentsIcon,
  ChatsIcon,
  ChecklistIcon,
  FolderIcon,
  MonitorIcon,
  PencilIcon,
  RecentsIcon,
  type K2IconProps,
} from '@/components/icons/K2Icons'
import type { DesktopKind } from './dock-model'
import type { DesktopAppId } from './types'

export const DOCK_KIND_LABELS: Record<DesktopKind, string> = {
  chat: 'Chat',
  terminal: 'Terminal',
  browser: 'Browser',
  file: 'Editor',
  design: 'Design',
  mobile: 'Mobile',
  'remote-desktop': 'Remote desktop',
  files: 'Files',
  agent: 'Agent',
  history: 'History',
  workspace: 'Workspace',
}

export const DOCK_KIND_ICONS: Record<DesktopKind, (props: K2IconProps) => React.JSX.Element> = {
  chat: ChatsIcon,
  terminal: FEATURE_ICONS.terminal,
  browser: FEATURE_ICONS.browser,
  file: PencilIcon,
  design: FEATURE_ICONS.design,
  mobile: FEATURE_ICONS.mobile,
  'remote-desktop': MonitorIcon,
  files: FolderIcon,
  agent: AgentsIcon,
  history: RecentsIcon,
  workspace: ChecklistIcon,
}

/** The drawer apps the launcher offers, in the drawers' order. */
export const DOCK_DRAWER_APPS: ReadonlyArray<{ id: DesktopAppId; kind: DesktopKind }> = [
  { id: 'app:files', kind: 'files' },
  { id: 'app:agent', kind: 'agent' },
  { id: 'app:history', kind: 'history' },
  { id: 'app:workspace', kind: 'workspace' },
]
