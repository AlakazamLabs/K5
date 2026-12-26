// The foot of Home's slim rail (Layout/PicturesRail.tsx), in place of the open
// sidebar's: the group icons, upright (one per group, the current one in the
// accent colour; five show, then it scrolls), the setup checklist's button
// while there are steps left, then search and the + (Add to Home).

import { RailButton, RailGlyph, RailSearchButton } from '@/components/Layout/RailButton'
import { NavFooterPlus } from '@/components/Sidebar/NavFooterButton'
import { SetupChecklistRailButton } from '@/components/SetupChecklist/SetupChecklist'
import { NAV_PALETTE_LABEL } from './HomeNavFooter'
import { useHomeAddPickerStore } from './home-room'
import HomeGroupBar from './groups/HomeGroupBar'
import type { HomeGroups } from './groups/useHomeGroups'

export function HomeRailFoot({ groups }: { groups: HomeGroups }): React.JSX.Element {
  return (
    <div data-rail-foot="home" data-rail-keep="">
      <div className="mb-1 flex w-full justify-center pt-1">
        <HomeGroupBar {...groups.bar} orientation="vertical" />
      </div>
      <SetupChecklistRailButton />
      <div className="mt-1 flex flex-col items-center gap-0.5">
        <RailSearchButton label={NAV_PALETTE_LABEL} />
        <RailButton label="Add to Home" part="add" aria-haspopup="dialog" data-home-add-open="rail" onClick={(e) => useHomeAddPickerStore.getState().setOpen(true, e.currentTarget)}>
          <RailGlyph>
            <NavFooterPlus />
          </RailGlyph>
        </RailButton>
      </div>
    </div>
  )
}
