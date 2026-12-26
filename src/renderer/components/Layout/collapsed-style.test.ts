import { describe, expect, it } from 'vitest'
import { collapsedHidesSidebar, useCollapsedStyle } from './collapsed-style'

describe('the collapsed sidebar\'s style', () => {
  it('guard: one style today, hidden: collapsed, nothing is drawn at the left and the sidebar peeks', () => {
    expect(useCollapsedStyle()).toBe('hidden')
    expect(collapsedHidesSidebar('hidden')).toBe(true)
  })
})
