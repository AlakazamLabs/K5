// The foot of the Server view's sidebar, as Home's: open, the ⌘K field and the
// + (Home/HomeNavFooter.tsx); in the slim pictures rail, the setup button,
// search and the + one over the other (Layout/RailFoot.tsx). The + opens this
// view's own menu: Create an agent, Add Workspace.

import { FooterPlusButton, NavFooterRow } from '@/components/Home/HomeNavFooter'
import { RailButton, RailGlyph } from '@/components/Layout/RailButton'
import { RailFoot } from '@/components/Layout/RailFoot'
import { AddMenu, ADD_MENU_LABEL, ADD_MENU_TITLE } from './add-menu'
import { NavFooterPlus } from './NavFooterButton'

export interface ServerAdd {
  addWorkspace: () => void
  /** Past the workspace limit with no focus groups. */
  disabled: boolean
}

export function ServerNavFooter({ addWorkspace, disabled }: ServerAdd): React.JSX.Element {
  return (
    <NavFooterRow>
      <AddMenu
        addWorkspace={addWorkspace}
        trigger={(t) => (
          <FooterPlusButton data-material="frost" data-home-add-open="server" data-tour="sidebar-add" data-rail-part="add" aria-label={ADD_MENU_LABEL} title={ADD_MENU_TITLE} disabled={disabled} {...t} />
        )}
      />
    </NavFooterRow>
  )
}

export function ServerRailFoot({ addWorkspace, disabled }: ServerAdd): React.JSX.Element {
  return (
    <RailFoot view="server">
      <AddMenu
        addWorkspace={addWorkspace}
        trigger={(t) => (
          <RailButton label={ADD_MENU_LABEL} hint={ADD_MENU_TITLE} part="add" disabled={disabled} {...t}>
            <RailGlyph>
              <NavFooterPlus />
            </RailGlyph>
          </RailButton>
        )}
      />
    </RailFoot>
  )
}
