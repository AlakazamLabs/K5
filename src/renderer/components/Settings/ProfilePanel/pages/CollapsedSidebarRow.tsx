// Sidebar page: what stays when the sidebar is collapsed (the agents'
// pictures, or nothing). Kept on this computer, like the collapsed state
// (Layout/collapsed-style.ts).

import { useId } from 'react'
import { Radio } from '@/components/ui'
import { useCollapsedStyleStore, type CollapsedStyle } from '@/components/Layout/collapsed-style'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SettingRow } from '../../controls/SettingControls'

export const COLLAPSED_SIDEBAR_SETTING_ID = 'sidebar.collapsed-style'
export const COLLAPSED_SIDEBAR_LABEL = 'When the sidebar is collapsed'
export const COLLAPSED_SIDEBAR_WHERE = 'On this computer.'
export const COLLAPSED_SIDEBAR_CHOICES: ReadonlyArray<{ value: CollapsedStyle; label: string; hint: string }> = [
  { value: 'pictures', label: 'Pictures', hint: "Your agents' pictures stay at the side. Hover over them to see the whole sidebar." },
  { value: 'hidden', label: 'Hidden', hint: "Nothing stays at the side. Hover at the window's left edge to see it." },
]

export default function CollapsedSidebarRow(): React.JSX.Element {
  const style = useCollapsedStyleStore((s) => s.style)
  const setStyle = useCollapsedStyleStore((s) => s.setStyle)
  const name = useId()
  return (
    <SettingRow settingId={COLLAPSED_SIDEBAR_SETTING_ID} label={COLLAPSED_SIDEBAR_LABEL} hint={COLLAPSED_SIDEBAR_WHERE} stack>
      <div role="radiogroup" aria-label={COLLAPSED_SIDEBAR_LABEL} className="flex w-full flex-col gap-3" data-collapsed-sidebar="">
        {COLLAPSED_SIDEBAR_CHOICES.map((c) => (
          <label key={c.value} className="flex cursor-pointer items-start gap-2.5">
            <Radio
              name={name}
              value={c.value}
              className="mt-0.5 flex-shrink-0"
              checked={style === c.value}
              onChange={() => setStyle(c.value)}
              aria-label={c.label}
              aria-describedby={`${name}-${c.value}`}
            />
            <span className="min-w-0">
              <span className={`block ${SETTING_ROW_LABEL}`}>{c.label}</span>
              <span id={`${name}-${c.value}`} className={`block ${SETTING_ROW_HINT}`}>{c.hint}</span>
            </span>
          </label>
        ))}
      </div>
    </SettingRow>
  )
}
