// The foot of the slim pictures rail (PicturesRail.tsx), in both views: what
// the view has over it (`above`: Home's group icons), the setup checklist's
// button while there are steps left, then search and the view's own +
// (`children`).

import { RailSearchButton } from './RailButton'
import { SetupChecklistRailButton } from '@/components/SetupChecklist/SetupChecklist'
import { NAV_PALETTE_LABEL } from '@/components/Home/HomeNavFooter'

export function RailFoot({ view, above, children }: { view: 'home' | 'server'; above?: React.ReactNode; children: React.ReactNode }): React.JSX.Element {
  return (
    <div data-rail-foot={view} data-rail-keep="">
      {above}
      <SetupChecklistRailButton />
      <div className="mt-1 flex flex-col items-center gap-0.5">
        <RailSearchButton label={NAV_PALETTE_LABEL} />
        {children}
      </div>
    </div>
  )
}
