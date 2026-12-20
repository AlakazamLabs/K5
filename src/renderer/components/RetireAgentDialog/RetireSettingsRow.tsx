// Settings → Workspaces / Agents → an agent: its retire row. The owner and
// admins get Retire… (or Bring back…); a Member sees only that an agent is
// retired, and nothing for a working one.

import React from 'react'
import { Button } from '@/components/ui'
import { SettingRow } from '@/components/Settings/controls/SettingControls'
import { retiredOn, type RetiredInfo } from '@/lib/agent-retire'
import { useRetireAgentDialogStore } from '@/stores/retire-agent-dialog'

export default function RetireSettingsRow({
  project,
  rights,
}: {
  project: { id: string; retired?: RetiredInfo | null }
  rights: { supported: boolean; may: boolean }
}): React.JSX.Element | null {
  if (!rights.may && !(rights.supported && project.retired)) return null
  return (
    <SettingRow
      label={project.retired ? `Retired ${retiredOn(project.retired.at)}` : 'Retire agent'}
      hint={
        project.retired
          ? 'It doesn’t work here now. Anyone who messages it is told so, and who to ask instead.'
          : 'It stops working here but keeps its folder, Thread and history. Anyone who messages it is told who to ask instead. You can bring it back.'
      }
    >
      {rights.may ? (
        <Button variant="quiet" onClick={() => useRetireAgentDialogStore.getState().open(project.id)}>
          {project.retired ? 'Bring back…' : 'Retire…'}
        </Button>
      ) : null}
    </SettingRow>
  )
}
