// The tiles' status mark, the phone's: one mark on a picture's lower right, cut
// into it by a ring of the page colour. The Desktop tiles (SidebarTile.tsx)
// and the collapsed sidebar's pictures (Sidebar/rail-picture.tsx) draw this
// one part, from one mapping (tileMark), at their own sizes (TileMetrics).
// Its styles sit under `.dsl-root` (desktop-sidebar-tiles.css).
import type { CSSProperties } from 'react'
import type { TileMark, TileMetrics } from '@/lib/desktop-mode/sidebar-tiles'
import './desktop-sidebar-tiles.css'

const MARK_FILL: Record<'failed' | 'done' | 'working' | 'monitoring', string> = {
  failed: 'var(--dsl-err)',
  done: 'var(--dsl-ok)',
  working: 'var(--dsl-work)',
  monitoring: 'var(--dsl-mon)',
}

/** Terminal's needs-you: its sharp triangle without its "!" (the
 *  page-colour backing, and the plate's wash over it as on the discs'
 *  rings), and with its heavy "!" cut out. */
const TRIANGLE_SOLID = 'M12 6.349 L19.256 18.3 L4.744 18.3 Z'
const TRIANGLE_CUT = 'M12 6.349 L19.256 18.3 L4.744 18.3 Z M10.2 10.2 h3.6 v4.2 h-3.6 Z M10.2 14.8 h3.6 v3.2 h-3.6 Z'
/** Glass's needs-you: the phone's (ActivityMark.tsx), lucide's TriangleAlert
 *  outline with its rounded corners and its lighter "!" cut out (even-odd),
 *  full size in its 24-unit box; and the outline alone for its backing. */
const TRIANGLE_ROUND = 'M21.73 18l-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3z'
const TRIANGLE_ROUND_CUT = TRIANGLE_ROUND + 'M13 9a1 1 0 0 0-2 0v4a1 1 0 0 0 2 0z' + 'M13 17a1 1 0 0 0-2 0a1 1 0 0 0 2 0z'
/** Done and failed: the phone's check and cross, cut out of the badge disc
 *  (scaled 0.62 about the centre, 2.6 units of weight, square caps, mitred). */
const CHECK_PATH = 'M4.5 12.5 L9.5 17.5 L19.5 6.5'
const CROSS_PATH = 'M6.5 6.5 L17.5 17.5 M17.5 6.5 L6.5 17.5'
const GLYPH_SCALE = 0.62
const GLYPH_STROKE = 2.6

/** One mark on the picture's lower right, the phone's: a plain disc in a
 *  ring of the page colour (working green with its pulse, monitoring the
 *  accent), done and failed a disc with the check or cross cut out, needs-you
 *  the triangle (Glass the phone's rounded one, Terminal its own sharp one).
 *  The box is the phone's 20px, its ring inside it. */
export function TileMarkView({ mark, m, title, place }: { mark: TileMark; m: TileMetrics; title: string; place?: { right: number; bottom: number } }): React.JSX.Element {
  const box = m.mark + 2 * m.ring
  const pos: CSSProperties = { right: place?.right ?? m.markInset, bottom: place?.bottom ?? m.markInset, width: box, height: box }
  if (mark === 'needs-you') {
    // Terminal: the triangle's ink is about 0.6 of its 24 box: drawn 1.62x
    // the discs' box (same centre), so it reads as large as a disc.
    const big = box * 1.62
    const units = (24 / big) * m.ring * 2
    // Glass: the phone's, its box the disc's, the ring stroked outside it.
    const ringUnits = (2 * m.ring * 24) / box
    return (
      <span className="dsl-mark" data-tile-mark="needs-you" role="img" aria-label={title} style={pos}>
        <svg
          className="dsl-tri-t"
          width={big}
          height={big}
          viewBox="0 0 24 24"
          aria-hidden
          style={{ position: 'absolute', left: (box - big) / 2, top: (box - big) / 2 - box * 0.1, overflow: 'visible' }}
        >
          <path className="dsl-tri-back" d={TRIANGLE_SOLID} strokeWidth={units} />
          <path className="dsl-tri-wash" d={TRIANGLE_SOLID} strokeWidth={units} />
          <path d={TRIANGLE_CUT} fillRule="evenodd" fill="var(--dsl-ny)" />
        </svg>
        <svg className="dsl-tri-g" width={box} height={box} viewBox="0 0 24 24" aria-hidden style={{ position: 'absolute', inset: 0, overflow: 'visible' }}>
          <path className="dsl-tri-back" d={TRIANGLE_ROUND} strokeWidth={ringUnits} />
          <path className="dsl-tri-wash" d={TRIANGLE_ROUND} strokeWidth={ringUnits} />
          <path d={TRIANGLE_ROUND_CUT} fillRule="evenodd" fill="var(--dsl-ny)" />
        </svg>
      </span>
    )
  }
  const glyph = mark === 'done' ? CHECK_PATH : mark === 'failed' ? CROSS_PATH : null
  // The phone's glyph sits in its 18-unit badge; here the badge is the disc.
  const glyphScale = GLYPH_SCALE * ((m.mark * 24) / box / 18)
  return (
    <span className="dsl-mark" data-tile-mark={mark} role="img" aria-label={title} style={pos}>
      {mark === 'working' && <span className="dsl-pulse" aria-hidden style={{ inset: -m.pulse, borderWidth: m.pulse }} />}
      <RingedDisc box={box} disc={m.mark} fill={MARK_FILL[mark]} />
      {glyph && (
        <svg className="dsl-disc-svg" width={box} height={box} viewBox="0 0 24 24" aria-hidden>
          <path
            className="dsl-glyph-cut"
            d={glyph}
            transform={`translate(12 12) scale(${glyphScale.toFixed(4)}) translate(-12 -12)`}
            fill="none"
            strokeWidth={GLYPH_STROKE / GLYPH_SCALE}
            strokeLinecap="square"
            strokeLinejoin="miter"
          />
        </svg>
      )}
    </span>
  )
}

/** A disc in a ring of the page colour (the plate's wash over it on a
 *  selected or hovered tile), drawn as circles: a mark stays a true circle
 *  whatever the Corner shape, as on the phone and the watch. */
function RingedDisc({ box, disc, fill }: { box: number; disc: number; fill: string }): React.JSX.Element {
  const c = box / 2
  return (
    <svg className="dsl-disc-svg" width={box} height={box} viewBox={`0 0 ${box} ${box}`} aria-hidden>
      <circle className="dsl-ring-page" cx={c} cy={c} r={c} />
      <circle className="dsl-ring-wash" cx={c} cy={c} r={c} />
      <circle cx={c} cy={c} r={disc / 2} fill={fill} />
    </svg>
  )
}
