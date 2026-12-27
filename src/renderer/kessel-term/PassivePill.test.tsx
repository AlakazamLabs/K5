// @vitest-environment jsdom
// The label on a terminal drawn at another viewer's size: a shut picture
// shown clearly smaller than its grid says how to see it whole, at the
// text's left edge, with room kept below the grid so it covers no row;
// everywhere else it keeps "viewing at C×R" at the right.

import { describe, expect, it } from 'vitest'
import { render } from '@testing-library/react'
import { fitShutPicture, openOrigin, PassivePill, SMALL_LABEL_ROOM_PX } from './PassivePill'

const BIG = { snapCols: 200, snapRows: 60, cellWidth: 8, cellHeight: 16, containerWidth: 900, containerHeight: 640, isActiveViewer: false, pinned: false, pendingResize: null }

describe('a shut picture shown small', () => {
  it('guard: small, with room kept under the grid for its label', () => {
    const plain = fitShutPicture(BIG, false)
    const shut = fitShutPicture(BIG, true)
    expect(plain.small).toBe(false)
    expect(shut.small).toBe(true)
    // The grid's bottom stays clear of the label's room.
    const gridBottom = shut.offsetY + BIG.snapRows * BIG.cellHeight * shut.scale
    expect(gridBottom).toBeLessThanOrEqual(BIG.containerHeight - SMALL_LABEL_ROOM_PX + 0.5)
  })

  it('guard: shut, it stands at the open terminal\'s own origin (the cell rest of the pane\'s fit, halved), at any box size', () => {
    for (const [w, h] of [[900, 640], [758, 645], [901, 637]]) {
      const box = { ...BIG, containerWidth: w, containerHeight: h }
      const open = openOrigin(box)!
      // The open terminal: its own fit, centred as the open layout does.
      const cols = Math.floor((w - 4) / 8)
      const rows = Math.floor((h - 4) / 16)
      expect(open).toEqual({ x: Math.floor((w - 4 - cols * 8) / 2), y: Math.floor((h - 4 - rows * 16) / 2) })
      const fits = fitShutPicture({ ...box, snapCols: 60, snapRows: 20 }, true)
      expect([fits.offsetX, fits.offsetY]).toEqual([open.x, open.y])
      const small = fitShutPicture(box, true)
      expect([small.offsetX, small.offsetY]).toEqual([open.x, open.y])
      // From there, the whole grid inside the box.
      expect(small.offsetX + box.snapCols * 8 * small.scale).toBeLessThanOrEqual(w - 4 + 0.01)
    }
  })

  it('guard: drawn at 0.95 to 1, the inset never pushes the last row out of the box, and stays the open one', () => {
    // 100 columns × 16 px rows in a box just under them.
    const box = { ...BIG, snapCols: 100, snapRows: 39, containerWidth: 790, containerHeight: 640 }
    const l = fitShutPicture(box, true)
    expect(l.scale).toBeLessThan(1)
    expect(l.offsetY + box.snapRows * box.cellHeight * l.scale).toBeLessThanOrEqual(box.containerHeight - 4 + 0.01)
    expect(l.offsetX + box.snapCols * box.cellWidth * l.scale).toBeLessThanOrEqual(box.containerWidth - 4 + 0.01)
    const open = openOrigin(box)!
    expect([l.offsetX, l.offsetY]).toEqual([open.x, open.y])
  })

  it('guard: a grid that fits is never "shown small"', () => {
    expect(fitShutPicture({ ...BIG, snapCols: 90, snapRows: 30 }, true).small).toBe(false)
  })

  it('guard: the words, by case', () => {
    const { container, rerender } = render(<PassivePill cols={200} rows={60} project={false} small textLeft={12} />)
    expect(container.textContent).toBe('Shown small to fit. Click to see it full size.')
    expect((container.firstChild as HTMLElement).style.left).toBe('12px')
    rerender(<PassivePill cols={200} rows={60} project small={false} textLeft={12} />)
    expect(container.textContent).toBe('viewing at 200×60 · project viewer')
    expect((container.firstChild as HTMLElement).style.right).toBe('8px')
  })
})
