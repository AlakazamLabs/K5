// The foot of Home's slim rail (Layout/RailFoot.tsx): the group icons, upright
// (one per group, the current one in the accent colour; five show, then it
// scrolls), then the setup button, search and the + (Add to Home).

import { RailButton, RailGlyph } from '@/components/Layout/RailButton'
import { RailFoot } from '@/components/Layout/RailFoot'
import { NavFooterPlus } from '@/components/Sidebar/NavFooterButton'
import { useHomeAddPickerStore } from './home-room'
import HomeGroupBar from './groups/HomeGroupBar'
import type { HomeGroups } from './groups/useHomeGroups'

export function HomeRailFoot({ groups }: { groups: HomeGroups }): React.JSX.Element {
  return (
    <RailFoot
      view="home"
      above={
        <div className="mb-1 flex w-full justify-center pt-1">
          <HomeGroupBar {...groups.bar} orientation="vertical" />
        </div>
      }
    >
      <RailButton label="Add to Home" part="add" aria-haspopup="dialog" data-home-add-open="rail" onClick={(e) => useHomeAddPickerStore.getState().setOpen(true, e.currentTarget)}>
        <RailGlyph>
          <NavFooterPlus />
        </RailGlyph>
      </RailButton>
    </RailFoot>
  )
}
