// Desktop mode: each dock app's name and glyph. The room's kinds reuse the
// tab strip's feature glyphs (`FEATURE_ICONS`), so a kind looks the same in
// the dock as on its tab; a file type has the name and glyph of the + menu
// (lib/doc-kinds); the drawer apps use the drawers' own glyphs. The bar, the
// tab strip and the Overview all read them here.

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
import { KindIcon } from '@/components/PlusMenu/kind-icons'
import { DOC_KINDS } from '@/lib/doc-kinds'
import type { DesktopKind } from './dock-model'
import type { DesktopAppId } from './types'

type DocWindowKind = Extract<DesktopKind, `doc:${string}`>
type OtherKind = Exclude<DesktopKind, DocWindowKind>
type KindGlyph = (props: K2IconProps) => React.JSX.Element

const LABELS: Record<OtherKind, string> = {
  chat: 'Chat',
  terminal: 'Terminal',
  browser: 'Browser',
  file: 'Editor',
  changes: 'Changes',
  design: 'Design',
  mobile: 'Mobile',
  'remote-desktop': 'Remote desktop',
  files: 'Files',
  agent: 'Agent',
  history: 'History',
  workspace: 'Workspace',
}

const ICONS: Record<OtherKind, KindGlyph> = {
  chat: ChatsIcon,
  terminal: FEATURE_ICONS.terminal,
  browser: FEATURE_ICONS.browser,
  file: PencilIcon,
  changes: FEATURE_ICONS.changes,
  design: FEATURE_ICONS.design,
  mobile: FEATURE_ICONS.mobile,
  'remote-desktop': MonitorIcon,
  files: FolderIcon,
  agent: AgentsIcon,
  history: RecentsIcon,
  workspace: ChecklistIcon,
}

/** The file types' own, by the kind of window. */
const DOCS = new Map<DesktopKind, { name: string; Icon: KindGlyph }>(
  DOC_KINDS.map((k) => [`doc:${k.id}`, { name: k.name, Icon: ({ size }) => <KindIcon icon={k.icon} size={size} /> }]),
)

const isDoc = (kind: DesktopKind): kind is DocWindowKind => kind.startsWith('doc:')

/** An app's name. A file type this version doesn't know is an Editor's. */
export function dockKindLabel(kind: DesktopKind): string {
  return isDoc(kind) ? (DOCS.get(kind)?.name ?? LABELS.file) : LABELS[kind]
}

/** An app's glyph: the same component each time. */
export function dockKindIcon(kind: DesktopKind): KindGlyph {
  return isDoc(kind) ? (DOCS.get(kind)?.Icon ?? ICONS.file) : ICONS[kind]
}

/** The drawer apps the launcher offers, in the drawers' order. */
export const DOCK_DRAWER_APPS: ReadonlyArray<{ id: DesktopAppId; kind: DesktopKind }> = [
  { id: 'app:files', kind: 'files' },
  { id: 'app:agent', kind: 'agent' },
  { id: 'app:history', kind: 'history' },
  { id: 'app:workspace', kind: 'workspace' },
]
