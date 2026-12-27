// Settings → General → Troubleshooting → "New + menu": the +'s panel, on by
// default; off, the + opens the earlier list (PlusMenu/old-plus-list.tsx).
// Kept on this computer.

import { Toggle } from '@/components/ui'
import { NEW_PLUS_MENU_KEY, newPlusMenuOn, useNewPlusMenuSwitch } from '@/components/PlusMenu/old-plus-list'
import { PRODUCT_NAME } from '@/lib/brand'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SaveError, SaveNote, SettingSwitchRow, useSaveStatus } from '../controls/SettingControls'

export const NEW_PLUS_MENU_LABEL = 'New + menu'
export const NEW_PLUS_MENU_HINT = 'Agents, apps and new files side by side, with search. Off: the list as before.'

/** Did this computer's storage keep the choice? */
function stored(on: boolean): boolean {
  try {
    void window.localStorage.getItem(NEW_PLUS_MENU_KEY)
    return newPlusMenuOn() === on
  } catch {
    return false
  }
}

export function NewPlusMenuRow(): React.JSX.Element {
  const [on, setOn] = useNewPlusMenuSwitch()
  const save = useSaveStatus()
  const flip = (next: boolean): void => {
    setOn(next)
    if (stored(next)) save.saved()
    else save.failed(`this computer's storage is blocked, so it lasts until ${PRODUCT_NAME} closes`)
  }
  return (
    <SettingSwitchRow
      settingId="general.new-plus-menu"
      control={
        <>
          <SaveNote state={save.state} />
          <Toggle checked={on} onChange={flip} aria-label={NEW_PLUS_MENU_LABEL} />
        </>
      }
    >
      <div className={SETTING_ROW_LABEL}>{NEW_PLUS_MENU_LABEL}</div>
      <div className={SETTING_ROW_HINT}>{NEW_PLUS_MENU_HINT}</div>
      <SaveError state={save.state} />
    </SettingSwitchRow>
  )
}
