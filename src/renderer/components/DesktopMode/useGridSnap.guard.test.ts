// guard: the open grid on a short window keeps whole rows and counts the
// tiles below, fail loud:
//   - its height is whole rows (at least one) and the cue's room, never a
//     row cut mid-way; every row fits: no snap;
//   - the cue counts the cells that end below the visible part.

import { describe, expect, it } from 'vitest'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { GRID_CUE_PX, GRID_CUE_ROOM_PX, GRID_FOOT_PX, gridCueLabel, gridCueRoom, hiddenMarkCount, hiddenTileCount, snapGridHeight, strongestHiddenMark } from './useGridSnap'

const HERE = dirname(fileURLToPath(import.meta.url))
const css = readFileSync(join(HERE, 'desktop-sidebar-tiles.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, ' ')
const body = (sel: string): string => {
  const at = css.indexOf(`${sel} {`)
  expect(at, sel).toBeGreaterThan(-1)
  return css.slice(at, css.indexOf('}', at))
}

describe('guard: whole rows on a short window', () => {
  it('snaps down to whole rows and the cue room; at least one row', () => {
    const pad = 8
    const row = 82
    const gap = 4
    for (const available of [120, 173, 200, 260, 300]) {
      const h = snapGridHeight(available, 4 * row + 3 * gap + pad + 10, pad, row, gap)!
      expect(h, String(available)).not.toBeNull()
      expect(h).toBeLessThanOrEqual(Math.max(available, pad + row + GRID_CUE_ROOM_PX))
      const rows = (h - pad - GRID_CUE_ROOM_PX + gap) / (row + gap)
      expect(Number.isInteger(rows), `${available}: ${rows} rows`).toBe(true)
      expect(rows).toBeGreaterThanOrEqual(1)
    }
    expect(snapGridHeight(173, 271, pad, row, gap)).toBe(pad + row + GRID_CUE_ROOM_PX)
    expect(snapGridHeight(300, 271, pad, row, gap)).toBeNull()
  })

  it('the cue counts the cells ending below the visible part', () => {
    expect(hiddenTileCount([90, 90, 90, 176, 176, 176, 262, 262, 262], 114)).toBe(6)
    expect(hiddenTileCount([90, 90, 90], 114)).toBe(0)
  })
})

describe('guard: the cue for the tiles below', () => {
  it('its dot is the strongest hidden mark: needs-you, then failed, then unread', () => {
    const t = (status: string | null, unread = false) => ({ status, unread })
    expect(strongestHiddenMark([t('done', true), t('failed'), t('needs-you')])).toBe('needs-you')
    expect(strongestHiddenMark([t('working', true), t('failed')])).toBe('failed')
    expect(strongestHiddenMark([t('idle', true), t('done')])).toBe('unread')
    expect(strongestHiddenMark([t('idle'), t('working')])).toBeNull()
  })

  it('is solid whatever is under it (the sidebar fill over the window colour), secondary ink, Terminal cut, never frost', () => {
    const more = body('.dsl-root .dsl-more')
    expect(more).toMatch(/background-color:\s*var\(--color-bg\)/)
    expect(more).toMatch(/background-image:\s*linear-gradient\(var\(--dsl-page\), var\(--dsl-page\)\)/)
    expect(more).toMatch(/color:\s*var\(--color-text-secondary\)/)
    expect(body('.dsl-root .dsl-more-cover')).toMatch(/var\(--color-bg\) 8px\)/)
    const src = readFileSync(join(HERE, 'DesktopSidebarTiles.tsx'), 'utf8')
    const chip = src.slice(src.indexOf('data-dsl-grid-more={snap.hidden}') - 400, src.indexOf('data-dsl-grid-more={snap.hidden}'))
    expect(chip).toContain('data-k2-chamfer="control"')
    expect(chip).not.toContain('data-material')
    expect(body('.dsl-root .dsl-more-mark[data-dsl-grid-more-mark="failed"]')).toMatch(/var\(--dsl-err\)/)
  })

  it('closes the grid: the tiles\' row gap, the cue, then the grid\'s own foot before the bar', () => {
    expect(gridCueRoom(1)).toBe(1 + GRID_CUE_PX + GRID_FOOT_PX)
    expect(gridCueRoom(6)).toBe(6 + 20 + 10)
    expect(GRID_CUE_ROOM_PX).toBe(gridCueRoom(1))
    const src = readFileSync(join(HERE, 'DesktopSidebarTiles.tsx'), 'utf8')
    expect(src).toContain('style={{ bottom: GRID_FOOT_PX }}')
    expect(src).toContain('<span aria-hidden="true" className="dsl-more-cover" style={{ height: snap.room }} />')
    // A tile focused by keyboard stays above the cue's room.
    expect(src).toContain('scrollStyle={{ scrollPaddingTop: 8, scrollPaddingBottom: snap.snapped ? snap.room : 0, paddingBottom: snap.snapped ? snap.room - GRID_FOOT_PX : 0 }}')
  })

  it('its tip and accessible name say what its dot means', () => {
    const t = (status: string | null, unread = false) => ({ status, unread })
    expect(gridCueLabel(6, null, 0)).toBe('Show 6 more tiles')
    expect(gridCueLabel(1, null, 0)).toBe('Show 1 more tile')
    expect(gridCueLabel(6, 'failed', 1)).toBe('Show 6 more tiles, 1 with an error')
    expect(gridCueLabel(6, 'failed', 2)).toBe('Show 6 more tiles, 2 with errors')
    expect(gridCueLabel(6, 'needs-you', 1)).toBe('Show 6 more tiles, 1 needs you')
    expect(gridCueLabel(6, 'needs-you', 2)).toBe('Show 6 more tiles, 2 need you')
    expect(gridCueLabel(6, 'unread', 3)).toBe('Show 6 more tiles, 3 unread')
    const tiles = [t('needs-you'), t('needs-you', true), t('failed'), t('idle', true)]
    expect(hiddenMarkCount(tiles, strongestHiddenMark(tiles))).toBe(2)
    const src = readFileSync(join(HERE, 'DesktopSidebarTiles.tsx'), 'utf8')
    expect(src).toContain('aria-label={gridCueLabel(snap.hidden, snap.mark, snap.marked)}')
    expect(src).toContain('title={tip(gridCueLabel(snap.hidden, snap.mark, snap.marked))}')
    // The dot in the sidebar's own colours: the needs-you mark's, the error red, the unread blue.
    expect(body('.dsl-root .dsl-more-mark')).toMatch(/background:\s*var\(--dsl-unread\)/)
    expect(body('.dsl-root .dsl-more-mark[data-dsl-grid-more-mark="needs-you"]')).toMatch(/var\(--dsl-ny\)/)
  })
})
