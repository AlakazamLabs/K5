// The file header's view switch (Preview | Edit, Preview | Source): the
// picked segment is the primary button's pair, `--color-accent-fill` under
// `--color-on-accent`, so its label reads at 4.5:1 or more in every look.
// `--color-accent` under white was 3.65:1 in Glass and Terminal dark.
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'

const src = readFileSync(join(dirname(fileURLToPath(import.meta.url)), 'FileViewerPane.tsx'), 'utf8')

describe('the view switch', () => {
  it('guard: the picked segment fills with --color-accent-fill and inks with --color-on-accent', () => {
    const start = src.indexOf('View mode toggle')
    expect(start).toBeGreaterThan(-1)
    const block = src.slice(start, src.indexOf('Word wrap toggle', start))
    // The picked branch of each segment's class (the label's own `? 'Source'` isn't one).
    const picked = (block.match(/\? '([^']*)'/g) ?? []).filter((p) => p.includes('bg-'))
    expect(picked).toHaveLength(2)
    for (const p of picked) {
      expect(p).toContain('bg-[var(--color-accent-fill)]')
      expect(p).toContain('text-[var(--color-on-accent)]')
      expect(p).not.toContain('bg-[var(--color-accent)]')
    }
  })
})
