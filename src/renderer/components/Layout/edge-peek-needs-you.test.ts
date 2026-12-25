// The edge's needs-you line names working agents only (edge-peek-needs-you).

import { describe, expect, it } from 'vitest'
import { needsYouNames, needsYouTip } from './edge-peek-needs-you'

const agent = (name: string, retired = false) => ({
  id: name,
  path: `/work/${name}`,
  name,
  retired: retired ? { at: 1, note: '', successor: '' } : null,
})

describe('needs-you names', () => {
  it('guard: a retired agent never lights the edge', () => {
    const projects = [agent('website'), agent('shop', true), agent('docs')]
    expect(needsYouNames(projects, () => true)).toBe('website, docs')
    expect(needsYouNames([agent('shop', true)], () => true)).toBe('')
    expect(needsYouTip('website, docs')).toBe('Needs you: website, docs')
    expect(needsYouTip('')).toBeUndefined()
  })
})
