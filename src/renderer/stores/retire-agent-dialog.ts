// The Retire Agent dialog (and, for an agent that is retired already, the
// one that brings it back). Opened from the agent menus, the Retired list
// and Settings → Workspaces / Agents. It belongs to the server it was opened
// on: a switch to another server closes it.

import { create } from 'zustand'
import { onActiveHostChange } from '@/stores/connect-host'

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

onActiveHostChange(() => useRetireAgentDialogStore.getState().close())
