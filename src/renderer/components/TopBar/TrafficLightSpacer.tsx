/**
 * Reserves space for macOS window controls on desktop.
 * Hosted web returns null so the top bar content starts at the left edge.
 * Width is `--k2-stoplight-spacer` (globals.css), which stores/style.ts
 * resizes on every app-zoom change so it matches the unscaled buttons. In
 * macOS full screen, where the buttons go, it takes no room
 * (lib/mac-fullscreen.ts, globals.css).
 */
import { useEffect, type JSX } from 'react'
import { TRAFFIC_LIGHT_SPACER_PX } from '@/web/features'
import { startMacFullscreenWatch } from '@/lib/mac-fullscreen'

export default function TrafficLightSpacer(): JSX.Element | null {
  useEffect(() => startMacFullscreenWatch(), [])
  if (TRAFFIC_LIGHT_SPACER_PX <= 0) return null
  return <div className="k2-stoplight-spacer" data-testid="stoplight-spacer" aria-hidden />
}
