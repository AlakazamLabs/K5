// Profile panel → Preferences → Sidebar: agents as tiles or as a list, the
// person's own choice (stores/agents-view.ts). It is kept on their home
// server, so it follows them to every computer and the web; a home server
// that can't keep it yet keeps it on this computer, and the row says so.
// Under it, what stays when the sidebar is collapsed: this computer's.

import { useAgentsViewStore } from '@/stores/agents-view'
import { agentsViewSwitchOn } from '@/lib/agents-view'
import { Toggle } from '@/components/ui'
import { SETTING_ROW_HINT, SettingRow, SettingsGroup } from '../../controls/SettingControls'
import CollapsedSidebarRow from './CollapsedSidebarRow'

export const AGENTS_VIEW_LABEL = 'Show agents as tiles'
export const AGENTS_VIEW_HINT = 'The first nine appear as tiles, as on the phone.'
export const AGENTS_VIEW_EVERYWHERE = 'On all your devices.'
export const AGENTS_VIEW_SETTING_ID = 'sidebar.agents-view'
/** A home server without homes-view-v1 keeps nothing: said in place of the line above. */
export const AGENTS_VIEW_LOCAL_ONLY = 'Only on this computer until your server is updated.'

export default function AgentsViewPage(): React.JSX.Element {
  const on = useAgentsViewStore((s) => agentsViewSwitchOn(s.view))
  const localOnly = useAgentsViewStore((s) => s.localOnly)
  const setTiles = useAgentsViewStore((s) => s.setTiles)
  return (
    <div className="w-full max-w-[var(--settings-page-max,52rem)] space-y-6 pb-6" data-testid="panel-agents-view">
      <header className="min-w-0">
        <h2 className="type-title text-[var(--color-text-primary)]">Sidebar</h2>
        <p className={SETTING_ROW_HINT}>How your agents show in the sidebar, in Home and on each server.</p>
      </header>
      <SettingsGroup card>
        <SettingRow
          settingId={AGENTS_VIEW_SETTING_ID}
          label={AGENTS_VIEW_LABEL}
          hint={
            <>
              {AGENTS_VIEW_HINT}
              <br />
              {localOnly ? AGENTS_VIEW_LOCAL_ONLY : AGENTS_VIEW_EVERYWHERE}
            </>
          }
        >
          <Toggle checked={on} onChange={setTiles} aria-label={AGENTS_VIEW_LABEL} data-agents-view-switch="" />
        </SettingRow>
        <CollapsedSidebarRow />
      </SettingsGroup>
    </div>
  )
}
