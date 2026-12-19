// The agent list's last section: the retired ones, folded by default. A row
// says since when; a press opens what is known about it, with Bring back.

import React, { useCallback, useState } from 'react'
import { retiredAgents, retiredOn } from '@/lib/agent-retire'
import { useProjectsStore } from '@/stores/projects'
import { useRetireAgentDialogStore } from '@/stores/retire-agent-dialog'
import { NAV_SECTION_HOVER_CLASS, NavCountTag, NavSectionChevron, NavSectionLabel } from './NavSection'
import ProjectAvatar from './ProjectAvatar'

const OPEN_KEY = 'k2:sidebar:retiredOpen'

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
        className={`no-drag w-full flex items-center gap-1.5 px-4 py-2 text-left cursor-pointer ${NAV_SECTION_HOVER_CLASS}`}
      >
        <NavSectionLabel>Retired</NavSectionLabel>
        <NavCountTag count={retired.length} testId="retired-count" />
        <span className="flex-1" />
        <NavSectionChevron collapsed={!open} />
      </button>
      {open ? (
        <div id="sidebar-agents-retired">
          {retired.map((p) => (
            <button
              key={p.id}
              type="button"
              data-retired-agent={p.id}
              onClick={() => openDialog(p.id)}
              onContextMenu={(e) => onContextMenu(e, p.id)}
              className="no-drag w-full flex items-center gap-2 px-4 py-1.5 text-left cursor-pointer hover:bg-[var(--color-row-hover)]"
            >
              <span className="flex-shrink-0 grayscale opacity-60">
                <ProjectAvatar projectPath={p.path} projectName={p.name} projectColor={p.color} projectId={p.id} iconUrl={p.iconUrl} size={20} />
              </span>
              <span className="min-w-0 flex-1">
                <span className="block truncate text-xs text-[var(--color-text-secondary)]">{p.name}</span>
                <span className="block truncate text-[10px] text-[var(--color-text-muted)]">Retired {p.retired ? retiredOn(p.retired.at) : ''}</span>
              </span>
            </button>
          ))}
        </div>
      ) : null}
    </div>
  )
}
