// A scene's number in block letters, counting up to what the daemon said.

import { useEffect, useId, useState } from 'react'
import { numberShape, type Tone } from '@/lib/look-back/blocks'
import { formatCount } from '@/lib/look-back/words'

const COUNT_FROM_MS = 300
const COUNT_MS = 1300

export function BlockNumber({ value, suffix, tone, still }: { value: number; suffix: string; tone: Tone; still: boolean }): React.JSX.Element {
  const id = useId()
  const [shown, setShown] = useState(still ? value : 0)
  useEffect(() => {
    if (still) {
      setShown(value)
      return
    }
    const start = performance.now()
    let frame = 0
    const tick = (now: number): void => {
      const p = Math.max(0, Math.min(1, (now - start - COUNT_FROM_MS) / COUNT_MS))
      setShown(Math.round(value * (1 - (1 - p) ** 3)))
      if (p < 1) frame = requestAnimationFrame(tick)
    }
    frame = requestAnimationFrame(tick)
    return () => cancelAnimationFrame(frame)
  }, [value, still])
  const full = `${formatCount(value)}${suffix}`
  const shape = numberShape(`${formatCount(shown)}${suffix}`)
  const paint = `url(#${id})`
  return (
    <svg className="lb-number" viewBox={`0 0 ${numberShape(full).w + 1} 11.4`} preserveAspectRatio="xMinYMax meet" role="img" aria-label={full}>
      <defs>
        <linearGradient id={id} gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="0" y2="10">
          <stop offset="0" stopColor={tone.top} />
          <stop offset="1" stopColor={tone.bottom} />
        </linearGradient>
      </defs>
      <g fill="none" stroke={paint} strokeWidth="0.13" strokeLinecap="square">
        <path transform="translate(0.8 0.8)" d={shape.edge} />
        <path transform="translate(0.45 0.45)" d={shape.edge} />
      </g>
      <path fill={paint} d={shape.fill} />
    </svg>
  )
}
