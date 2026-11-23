// vite-modules.mjs <vite config> <out dir> <modules.json>
//
// The third-party notices' npm half: what the renderer's production build
// really bundles. Runs Vite's own build (the project's vite, its config
// file, mode production) into a scratch out dir, with Vite's manifest on,
// and writes every module ID Rollup placed in a chunk, plus the manifest,
// to <modules.json>. The reporting plugin is this file's: no dependency,
// and the config file is read as it is (its own plugins run as in a
// release build). scripts/notices/third-party-notices.sh npm-modules runs
// it; notices.py maps the IDs to packages.
import { build } from 'vite'
import { readFileSync, writeFileSync, existsSync } from 'node:fs'
import { resolve, join } from 'node:path'

const [config, outDir, outJson] = process.argv.slice(2)
if (!config || !outDir || !outJson) {
  console.error('usage: node scripts/notices/vite-modules.mjs <vite config> <out dir> <modules.json>')
  process.exit(2)
}
const ids = new Set()
let chunks = 0
await build({
  configFile: resolve(config),
  mode: 'production',
  logLevel: 'warn',
  build: { outDir: resolve(outDir), emptyOutDir: true, manifest: true },
  plugins: [
    {
      name: 'k2-notices-module-ids',
      enforce: 'post',
      generateBundle(_options, bundle) {
        for (const file of Object.values(bundle)) {
          if (file.type !== 'chunk') continue
          chunks += 1
          const list = file.moduleIds ?? Object.keys(file.modules ?? {})
          for (const id of list) ids.add(id)
        }
      },
    },
  ],
})
const manifestPath = join(resolve(outDir), '.vite', 'manifest.json')
const manifest = existsSync(manifestPath) ? JSON.parse(readFileSync(manifestPath, 'utf8')) : null
if (!manifest) {
  console.error(`vite-modules: no manifest at ${manifestPath}`)
  process.exit(1)
}
if (ids.size === 0) {
  console.error('vite-modules: the build put no module in any chunk')
  process.exit(1)
}
writeFileSync(outJson, JSON.stringify({ config, chunks, modules: [...ids].sort(), manifest }, null, 1) + '\n')
console.log(`vite-modules: ${config}: ${chunks} chunks, ${ids.size} modules -> ${outJson}`)
