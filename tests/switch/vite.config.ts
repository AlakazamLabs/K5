// The app as it ships (a production build), with the few live stores a spec steers the window by put on
// `window.__switch`. Build: npx vite build --config tests/switch/vite.config.ts   (out/switch)
import { mergeConfig, type Plugin } from 'vite'
import { resolve } from 'path'
import base from '../../vite.config'

const expose: Plugin = {
  name: 'switch-bench-expose',
  enforce: 'pre',
  transform(code, id) {
    if (!id.endsWith('/src/renderer/index.tsx')) return null
    return `${code}
;import { useConnectHostStore as __h } from '@/stores/connect-host'
;import { useProjectsStore as __p } from '@/stores/projects'
;import { useTabsStore as __t } from '@/stores/tabs'
;import { usePageViewStore as __v } from '@/stores/page-view'
;import { useSettingsStore as __s } from '@/stores/settings'
;import { useRetainedChatStore as __r } from '@/stores/retained-chat'
;import { useCommandPaletteStore as __c } from '@/stores/command-palette'
;import { useRunningAgentsStore as __a } from '@/stores/running-agents'
;import { useConfirmDialogStore as __d } from '@/stores/confirm-dialog'
;(window as any).__switch = { palette: __c, running: __a, hosts: __h, projects: __p, tabs: __t, page: __v, settings: __s, retained: __r, dialog: __d }
`
  },
}

export default mergeConfig(base, {
  plugins: [expose],
  build: { outDir: resolve(__dirname, '../../out/switch'), emptyOutDir: true },
})
