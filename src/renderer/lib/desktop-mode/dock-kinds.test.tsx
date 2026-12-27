// @vitest-environment jsdom
// The bar's names and icons, from one place: every kind has both, a file type
// has the + menu's, no two look alike, and all are as large and as strong.

import { cleanup, render } from '@testing-library/react'
import { afterEach, describe, expect, it } from 'vitest'
import { DOC_KINDS } from '@/lib/doc-kinds'
import { KindIcon } from '@/components/PlusMenu/kind-icons'
import { dockKindIcon, dockKindLabel } from './dock-kinds'
import { DESKTOP_KIND_ORDER } from './dock-model'

afterEach(cleanup)
const svg = (el: React.JSX.Element): SVGSVGElement => render(el).container.querySelector('svg')!
const drawing = (s: SVGSVGElement): string => s.innerHTML

describe('an app\'s name and icon', () => {
  it('guard: a file type has the + menu\'s name and icon; Changes its own; any other file the Editor\'s', () => {
    for (const k of DOC_KINDS) {
      const Icon = dockKindIcon(`doc:${k.id}`)
      expect(dockKindLabel(`doc:${k.id}`)).toBe(k.name)
      expect(drawing(svg(<Icon size={20} />)), k.id).toBe(drawing(svg(<KindIcon icon={k.icon} />)))
    }
    expect([dockKindLabel('changes'), dockKindLabel('file')]).toEqual(['Changes', 'Editor'])
  })

  it('guard: no two apps look alike: a web page is not the Browser', () => {
    const drawn = DESKTOP_KIND_ORDER.map((kind) => {
      const Icon = dockKindIcon(kind)
      return drawing(svg(<Icon size={20} />))
    })
    expect(new Set(drawn).size).toBe(DESKTOP_KIND_ORDER.length)
  })

  it('guard: every icon takes the size it is given and the colour around it', () => {
    for (const kind of DESKTOP_KIND_ORDER) {
      const Icon = dockKindIcon(kind)
      const s = svg(<Icon size={20} />)
      expect([kind, s.getAttribute('width'), s.getAttribute('height')]).toEqual([kind, '20', '20'])
      expect([kind, s.getAttribute('class') ?? '']).toEqual([kind, ''])
    }
  })
})
