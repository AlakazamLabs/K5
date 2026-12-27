// @vitest-environment jsdom
// A Thread message's menu under the app zoom: from "More" it opens just under
// the button, and the Thread it keeps inside is the Thread's own box.

import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useContextMenuStore } from '@/stores/context-menu'
import { resetAppZoomForTest } from '@/test-utils/app-zoom'
import { expectMenuAtItsButton, layOut, ZOOMED } from '@/test-utils/menu-anchor'
import { ThreadMessageMoreButton, threadMenuBounds } from './ThreadMessageMenu'

afterEach(() => {
  cleanup()
  resetAppZoomForTest()
})

describe('a Thread message\'s menu under the app zoom', () => {
  it('guard: from More it opens just under the button', async () => {
    render(<ThreadMessageMoreButton onOpen={(x, y) => void useContextMenuStore.getState().show(x, y, [{ id: 'copy', label: 'Copy' }])} />)
    await expectMenuAtItsButton(() => screen.getByRole('button'), () => fireEvent.click(screen.getByRole('button')))
  })

  it('guard: it keeps inside the Thread\'s own box', () => {
    const el = document.createElement('div')
    const box = { left: 100, top: 40, width: 600, height: 500 }
    for (const at of ZOOMED) {
      layOut(el, at, box)
      void useContextMenuStore.getState().show(0, 0, [{ id: 'copy', label: 'Copy' }], { bounds: { ...threadMenuBounds(el), inset: 0 } })
      expect([at, useContextMenuStore.getState().bounds]).toEqual([at, { left: 100, top: 40, right: 700, bottom: 540 }])
      useContextMenuStore.getState().close()
    }
  })
})
