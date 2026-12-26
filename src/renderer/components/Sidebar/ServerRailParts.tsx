// What the collapsed Server sidebar has in the pictures rail
// (Layout/PicturesRail.tsx) beside its lists:
//
//   - Search. Slid out, a row of its own at the top, beside "Show sidebar":
//     the command palette's field. Slim, a button in the row under it, where
//     the first header is, so no picture moves for it.
//   - The foot, slim: the open footer's Add, as the +.

import { TAB_STRIP_HEIGHT } from '@/lib/tab-strip'
import { RailButton, RailGlyph, RailSearchButton } from '@/components/Layout/RailButton'
import { NavPaletteField } from '@/components/Home/HomeNavFooter'
import { AddMenu, ADD_MENU_LABEL, ADD_MENU_TITLE } from './add-menu'
import { NavFooterPlus } from './NavFooterButton'

/** The command palette's button in the Server view's sidebars. */
export const PALETTE_BUTTON_LABEL = 'Command Palette (⌘K)'

export function RailSearch({ slim }: { slim: boolean }): React.JSX.Element {
  return (
    <>
      <div className={`flex ${TAB_STRIP_HEIGHT} flex-shrink-0 items-center border-b border-[var(--color-border)] pr-3 no-drag`} data-rail-search-row="">
        {!slim && <NavPaletteField height={28} />}
      </div>
      {slim && (
        <div data-rail-second="" data-rail-keep="">
          <RailSearchButton label={PALETTE_BUTTON_LABEL} />
        </div>
      )}
    </>
  )
}

export function ServerRailFoot({ addWorkspace, disabled }: { addWorkspace: () => void; disabled: boolean }): React.JSX.Element {
  return (
    <div data-rail-foot="server" data-rail-keep="">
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
    </div>
  )
}
