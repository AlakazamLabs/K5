// The agent list's last section: the retired ones, folded by default. A row
// says since when; a press opens what is known about it, with Bring back.
// Each row also says so at its right: "Bring back…" for the owner or an
// admin (it opens the same dialog), "Ask an admin" for anyone else; neither
// until the role is known. Only the unfolded rows ask who this is.

import React, { useCallback, useState } from 'react'
import { retiredAgents, retiredOn } from '@/lib/agent-retire'
import { useProjectsStore, type ProjectWithWorkspaces } from '@/stores/projects'
import { useRetireAgentDialogStore } from '@/stores/retire-agent-dialog'
import { useRetireRights } from '@/components/RetireAgentDialog/retire-rights'
import { useTip } from '@/lib/tip'
import { NAV_SECTION_HOVER_CLASS, NavSectionChevron, NavSectionLabel } from './NavSection'
import ProjectAvatar from './ProjectAvatar'
import { CountTag } from '@/components/ui/CountTag'

const OPEN_KEY = 'k2:sidebar:retiredOpen'

export const BRING_BACK_ROW_LABEL = 'Bring back…'
export const ASK_ADMIN_LABEL = 'Ask an admin'
export const ASK_ADMIN_TIP = "Only the server's owner or an admin can bring an agent back."

function readOpen(): boolean {
  try {
    return localStorage.getItem(OPEN_KEY) === '1'
  } catch {
    return false
  }
}

export default function RetiredAgents({
  onContextMenu,
}: {
  onContextMenu: (e: React.MouseEvent, projectId: string) => void
}): React.JSX.Element | null {
  const projects = useProjectsStore((s) => s.projects)
  const openDialog = useRetireAgentDialogStore((s) => s.open)
  const [open, setOpen] = useState(readOpen)
  const toggle = useCallback(() => {
    setOpen((was) => {
      try {
        localStorage.setItem(OPEN_KEY, was ? '0' : '1')
      } catch {
        // Private storage off: it folds for this window only.
      }
      return !was
    })
  }, [])
  const retired = retiredAgents(projects)
  if (retired.length === 0) return null
  return (
    <div data-nav-section="retired" className="mt-2 border-t border-[var(--color-border)]">
      <button
        type="button"
        onClick={toggle}
        aria-expanded={open}
        aria-controls="sidebar-agents-retired"
        className={`no-drag w-full flex items-center gap-1.5 pl-4 pr-[11px] py-2 text-left cursor-pointer ${NAV_SECTION_HOVER_CLASS}`}
      >
        <NavSectionLabel>Retired</NavSectionLabel>
        <CountTag count={retired.length} data-testid="retired-count" />
        <span className="flex-1" />
        <NavSectionChevron collapsed={!open} />
      </button>
      {open ? (
        <div id="sidebar-agents-retired">
          <RetiredRows retired={retired} openDialog={openDialog} onContextMenu={onContextMenu} />
        </div>
      ) : null}
    </div>
  )
}

/** The unfolded rows; the only part that asks the viewer's role. */
function RetiredRows({
  retired,
  openDialog,
  onContextMenu,
}: {
  retired: readonly ProjectWithWorkspaces[]
  openDialog: (id: string) => void
  onContextMenu: (e: React.MouseEvent, projectId: string) => void
}): React.JSX.Element {
  const rights = useRetireRights()
  const tip = useTip()
  return (
    <>
      {retired.map((p) => (
        <div key={p.id} data-retired-row="" className="group flex items-center hover:bg-[var(--color-row-hover)]">
          <button
            type="button"
            data-retired-agent={p.id}
            onClick={() => openDialog(p.id)}
            onContextMenu={(e) => onContextMenu(e, p.id)}
            className="no-drag min-w-0 flex-1 flex items-center gap-2 pl-4 pr-2 py-1.5 text-left cursor-pointer"
          >
            <span className="flex-shrink-0 grayscale opacity-60">
              <ProjectAvatar projectPath={p.path} projectName={p.name} projectColor={p.color} projectId={p.id} iconUrl={p.iconUrl} size={20} />
            </span>
            <span className="min-w-0 flex-1">
              <span className="block truncate text-xs text-[var(--color-text-secondary)]">{p.name}</span>
              <span className="block truncate text-[10px] text-[var(--color-text-muted)] group-hover:text-[var(--color-text-secondary)] group-focus-within:text-[var(--color-text-secondary)]">Retired {p.retired ? retiredOn(p.retired.at) : ''}</span>
            </span>
          </button>
          {rights.known && rights.may ? (
            <button
              type="button"
              data-retired-bring-back={p.id}
              aria-label={`Bring back ${p.name}…`}
              onClick={() => openDialog(p.id)}
              className="no-drag k2-focus flex-none mr-3 min-h-6 px-1.5 rounded-[var(--radius-selector)] text-[10px] text-[var(--color-accent-text)] hover:underline cursor-pointer"
            >
              {BRING_BACK_ROW_LABEL}
            </button>
          ) : rights.known && rights.supported ? (
            <span data-retired-ask-admin={p.id} title={tip(ASK_ADMIN_TIP)} className="flex-none mr-3 px-1.5 text-[10px] text-[var(--color-text-muted)] group-hover:text-[var(--color-text-secondary)] group-focus-within:text-[var(--color-text-secondary)]">
              {ASK_ADMIN_LABEL}
            </span>
          ) : null}
        </div>
      ))}
    </>
  )
}
