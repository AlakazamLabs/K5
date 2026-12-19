// The Retire Agent dialog (and, for an agent that is retired already, the
// one that brings it back). Opened from the agent menus, the Retired list
// and Settings → Workspaces / Agents.

import { create } from 'zustand'

interface RetireAgentDialogState {
  projectId: string | null
  open: (projectId: string) => void
  close: () => void
}

export const useRetireAgentDialogStore = create<RetireAgentDialogState>((set) => ({
  projectId: null,
  open: (projectId) => set({ projectId }),
  close: () => set({ projectId: null }),
}))
