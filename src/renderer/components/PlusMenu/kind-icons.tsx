// One glyph per kind of file (the + panel, and Desktop mode's bar, tab strip
// and Overview), and the "opens in multiplayer" mark. Simple line drawings on
// a 16 px grid in the current text colour, at the size the panel's other
// glyphs are (14 px) unless given another. Board reuses the app's own Board
// glyph; a web page is a page, never the Browser's globe.

import { createContext, useContext } from 'react'
import type { DocKindIcon } from '@/lib/doc-kinds'
import { FEATURE_ICONS } from '@/components/icons/feature-icons'

/** The drawn size: the panel's 14 px unless a caller asks for another (Settings' app list draws 16). */
const IconSize = createContext(14)

function Line({ children }: { children: React.ReactNode }): React.JSX.Element {
  const size = useContext(IconSize)
  return (
    <svg viewBox="0 0 16 16" width={size} height={size} fill="none" stroke="currentColor" strokeWidth={1.3} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      {children}
    </svg>
  )
}

/** A page with a folded corner, and what is on it. */
function Page({ children }: { children?: React.ReactNode }): React.JSX.Element {
  return (
    <Line>
      <path d="M4 1.75h5.25L12.5 5v9.25H4z" />
      <path d="M9.25 1.75V5h3.25" />
      {children}
    </Line>
  )
}

export function KindIcon({ icon, size = 14 }: { icon: DocKindIcon; size?: number }): React.JSX.Element {
  return (
    <IconSize.Provider value={size}>
      <KindGlyph icon={icon} size={size} />
    </IconSize.Provider>
  )
}

function KindGlyph({ icon, size }: { icon: DocKindIcon; size: number }): React.JSX.Element {
  switch (icon) {
    case 'document':
      return (
        <Page>
          <path d="M6 8h4.5M6 10.25h4.5M6 12.5h3" />
        </Page>
      )
    case 'text':
      return (
        <Page>
          <path d="M8.25 8.25v4M6.25 10.25h4" />
        </Page>
      )
    case 'table':
      return (
        <Line>
          <rect x="2" y="3" width="12" height="10" rx="1" />
          <path d="M2 6.5h12M2 9.75h12M6 3v10" />
        </Line>
      )
    case 'web':
      // A page in its window: a heading and a line under the bar. A globe on
      // a page this small is a blot.
      return (
        <Line>
          <rect x="1.75" y="2.75" width="12.5" height="10.5" rx="1" />
          <path d="M1.75 5.75h12.5M4.5 8.5h7M4.5 10.75h4" />
        </Line>
      )
    case 'code':
      return (
        <Line>
          <path d="M5.5 4.5 2 8l3.5 3.5M10.5 4.5 14 8l-3.5 3.5M9 3.5l-2 9" />
        </Line>
      )
    case 'data':
      return (
        <Line>
          <path d="M6 2.5c-1.5 0-2 .75-2 2v1.75c0 .9-.6 1.5-1.5 1.75.9.25 1.5.85 1.5 1.75v1.75c0 1.25.5 2 2 2M10 2.5c1.5 0 2 .75 2 2v1.75c0 .9.6 1.5 1.5 1.75-.9.25-1.5.85-1.5 1.75v1.75c0 1.25-.5 2-2 2" />
        </Line>
      )
    case 'board':
      return <FEATURE_ICONS.board size={size} />
    case 'cad':
      return (
        <Line>
          <path d="M2.5 13.5h11M2.5 13.5V2.5M2.5 13.5 12 4" />
          <path d="M2.5 9.5a4 4 0 0 1 4 4" />
        </Line>
      )
    case 'presentation':
      return (
        <Line>
          <rect x="2" y="2.5" width="12" height="8.5" rx="1" />
          <path d="M8 11v2.5M5.5 13.5h5M5 8.5l2-2 1.5 1.25L11 5" />
        </Line>
      )
  }
}

/** Two people: a new file of this kind opens in multiplayer. */
export function PeopleIcon(): React.JSX.Element {
  return (
    <Line>
      <circle cx="6" cy="5.5" r="2.25" />
      <path d="M1.75 13.5c.4-2.4 2.1-3.75 4.25-3.75s3.85 1.35 4.25 3.75" />
      <path d="M10.75 3.4a2.25 2.25 0 0 1 0 4.2M12 9.9c1.2.5 2 1.6 2.25 3.6" />
    </Line>
  )
}
