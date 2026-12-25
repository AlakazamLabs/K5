// How much wider the open sidebar's default width is drawn while it draws
// tiles (lib/desktop-mode/sidebar-tiles.ts: TILE_OPEN_EXTRA_PX; 0
// otherwise). Layout sets it; the drawn width (stores/sidebar.ts) and a
// drag's start (ResizeHandle) read it, so all three agree.

import { create } from 'zustand'

interface TilesExtraState {
  px: number
  set: (px: number) => void
}

export const useSidebarTilesExtraStore = create<TilesExtraState>((set, get) => ({
  px: 0,
  set: (px) => {
    if (get().px !== px) set({ px })
  },
}))
