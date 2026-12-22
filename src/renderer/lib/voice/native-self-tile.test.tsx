// @vitest-environment jsdom
//
// Your picture in your own call tile (Instant self-view): the rect Rust's
// view follows, clipped and zoomed, its holes, when it hides, and the hook
// that sends it.

import { act, cleanup, render, renderHook, screen, within } from '@testing-library/react'
import { useRef } from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { claimBrowserOverlay, resetBrowserOverlaysForTest } from '@/lib/browser-overlay'
import {
  __resetSelfTileForTests,
  clipBox,
  clipsOf,
  coveringKind,
  cssPx,
  HIDDEN_TILE,
  measureTile,
  moving,
  sameTileFrame,
  tileFrame,
  useNativeSelfViewTile,
  type TileFrame,
  type TileInputs,
} from './native-self-tile'
import { __setSelfViewOpsForTests, useNativeSelfView } from './native-self-view'
import { createVideoController } from '@/stores/video-core'
import { FakeVideoEngine } from './fake-video-engine'
import { fakeWebCodecs, RecordingSurface } from './fake-webcodecs'
import VideoTileView from '@/components/Voice/VideoTile'
import CallExpanded from '@/components/Voice/CallExpanded'
import type { CallControlsProps } from '@/components/Voice/CallControls'
import { expandCall, shrinkCall } from '@/stores/call-expand'
import type { VoiceCall } from '@/stores/voice-core'
import { boxScale } from '@/lib/app-zoom'
import { applyAppZoomForOlderWebKitTest, applyAppZoomForTest, resetAppZoomForTest } from '@/test-utils/app-zoom'
import { fakeTrack } from './fake-video-engine'
import type { VideoTile } from './video-labels'

const view = { left: 0, top: 0, width: 1200, height: 800 }

function inputs(over: Partial<TileInputs> = {}): TileInputs {
  return {
    box: { left: 100, top: 100, width: 320, height: 180 },
    clips: [view],
    radiusCss: 11,
    zoom: 1,
    chips: [],
    claims: [],
    fullscreen: false,
    scale: 2,
    ...over,
  }
}

describe('the rect', () => {
  it('is the picture box in window px, its radius times the app zoom', () => {
    expect(tileFrame(inputs({ zoom: 1.5 }))).toEqual({ visible: true, x: 100, y: 100, w: 320, h: 180, radius: 16.5, holes: [], scale: 2 })
  })

  it('is clipped by what scrolls or clips it and by the window, and hidden when nothing is left', () => {
    // A scrolling panel shows only the tile's top 60 px.
    const f = tileFrame(inputs({ clips: [{ left: 0, top: 0, width: 1200, height: 160 }, view] }))
    expect(f).toMatchObject({ visible: true, x: 100, y: 100, w: 320, h: 60 })
    expect(tileFrame(inputs({ clips: [{ left: 0, top: 0, width: 50, height: 800 }, view] }))).toBe(HIDDEN_TILE)
    expect(clipBox({ left: 0, top: 0, width: 10, height: 10 }, { left: 10, top: 0, width: 10, height: 10 })).toBeNull()
  })

  it('carries the chips over the picture and the overlays over it as holes, and hides under a full-window one', () => {
    const f = tileFrame(
      inputs({
        zoom: 2,
        chips: [{ box: { left: 106, top: 258, width: 80, height: 16 }, radiusCss: 8 }],
        claims: [{ x: 300, y: 50, width: 200, height: 120 }],
      }),
    )
    expect(f.holes).toEqual([
      { x: 106, y: 258, w: 80, h: 16, radius: 16 },
      { x: 300, y: 50, w: 200, h: 120, radius: 0 },
    ])
    expect(tileFrame(inputs({ fullscreen: true }))).toBe(HIDDEN_TILE)
  })

  it('reads a CSS length and knows which claims cover and which only move', () => {
    expect(cssPx('12px 8px')).toBe(12)
    expect(cssPx('')).toBe(0)
    expect(cssPx(undefined)).toBe(0)
    const claim = (kind: 'modal' | 'menu' | 'popover' | 'toast' | 'drag' | 'motion') => ({ id: 1, kind, area: 'fullscreen' as const, element: null })
    expect(['modal', 'menu', 'popover', 'toast'].every((k) => coveringKind(claim(k as 'menu')))).toBe(true)
    expect(coveringKind(claim('motion'))).toBe(false)
    expect(moving([claim('menu')])).toBe(false)
    expect(moving([claim('drag')])).toBe(true)
  })

  it('is the same only with the same place and holes', () => {
    const a = tileFrame(inputs())
    expect(sameTileFrame(a, tileFrame(inputs()))).toBe(true)
    expect(sameTileFrame(a, tileFrame(inputs({ box: { left: 101, top: 100, width: 320, height: 180 } })))).toBe(false)
    expect(sameTileFrame(a, tileFrame(inputs({ chips: [{ box: { left: 1, top: 1, width: 1, height: 1 }, radiusCss: 0 }] })))).toBe(false)
    expect(sameTileFrame(HIDDEN_TILE, HIDDEN_TILE)).toBe(true)
    expect(sameTileFrame(null, HIDDEN_TILE)).toBe(false)
  })

  it('finds every ancestor that clips or scrolls, none past a fixed box, and never a box-less one', () => {
    const outer = document.createElement('div')
    outer.style.overflow = 'hidden'
    outer.getBoundingClientRect = () => ({ left: 5, top: 6, width: 7, height: 8 }) as DOMRect
    const contents = document.createElement('div')
    contents.style.display = 'contents'
    contents.style.overflow = 'hidden'
    const el = document.createElement('div')
    contents.appendChild(el)
    outer.appendChild(contents)
    document.body.appendChild(outer)
    expect(clipsOf(el)).toEqual([{ left: 5, top: 6, width: 7, height: 8 }])
    // The floating tile is position:fixed: an overflow:hidden page around it
    // doesn't clip it.
    el.style.position = 'fixed'
    expect(clipsOf(el)).toEqual([])
    const inner = document.createElement('div')
    el.appendChild(inner)
    expect(clipsOf(inner)).toEqual([])
    // A fixed box that clips itself still clips what is in it.
    el.style.overflow = 'hidden'
    el.getBoundingClientRect = () => ({ left: 1, top: 2, width: 3, height: 4 }) as DOMRect
    expect(clipsOf(inner)).toEqual([{ left: 1, top: 2, width: 3, height: 4 }])
    outer.remove()
  })
})

// ── The hook ────────────────────────────────────────────────────────────

let frames: TileFrame[] = []
let rafs: Array<() => void> = []
const flush = (): void =>
  act(() => {
    for (let i = 0; i < 5 && rafs.length; i++) rafs.splice(0).forEach((f) => f())
  })

beforeEach(() => {
  frames = []
  rafs = []
  __resetSelfTileForTests()
  resetBrowserOverlaysForTest()
  vi.stubGlobal('requestAnimationFrame', (cb: () => void) => {
    rafs.push(cb)
    return rafs.length
  })
  vi.stubGlobal('cancelAnimationFrame', () => {})
  __setSelfViewOpsForTests({ tell: async () => true, listen: async () => () => {}, frame: (f) => frames.push(f) })
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  __setSelfViewOpsForTests(null)
  resetBrowserOverlaysForTest()
})

function Tile({ on, live, left = 100 }: { on: boolean; live: boolean; left?: number }) {
  const media = useRef<HTMLDivElement>(null)
  const tile = useRef<HTMLDivElement>(null)
  useNativeSelfViewTile(media, tile, { on, live })
  return (
    // jsdom has no layout: each element says where it is.
    <div ref={tile} data-testid="tile">
      <div
        ref={(el) => {
          media.current = el
          if (el) el.getBoundingClientRect = () => ({ left, top: 100, width: 320, height: 180 }) as DOMRect
        }}
      />
      <span
        data-native-self-hole=""
        ref={(el) => {
          if (el) el.getBoundingClientRect = () => ({ left: left + 6, top: 258, width: 80, height: 16 }) as DOMRect
        }}
      />
    </div>
  )
}

describe('the hook', () => {
  it('sends the picture box and its chip on the next frame, and nothing again until it moves', () => {
    const { rerender } = render(<Tile on live />)
    flush()
    expect(frames).toHaveLength(1)
    expect(frames[0]).toMatchObject({ visible: true, x: 100, y: 100, w: 320, h: 180 })
    expect(frames[0].holes).toEqual([{ x: 106, y: 258, w: 80, h: 16, radius: 0 }])
    act(() => void window.dispatchEvent(new Event('resize')))
    flush()
    expect(frames).toHaveLength(1)
    rerender(<Tile on live left={140} />)
    act(() => void window.dispatchEvent(new Event('resize')))
    flush()
    expect(frames.at(-1)).toMatchObject({ x: 140 })
  })

  it('hides while the camera is not live, and on unmount', () => {
    const { rerender, unmount } = render(<Tile on live />)
    flush()
    rerender(<Tile on live={false} />)
    expect(frames.at(-1)).toEqual(HIDDEN_TILE)
    rerender(<Tile on live />)
    flush()
    expect(frames.at(-1)?.visible).toBe(true)
    unmount()
    expect(frames.at(-1)).toEqual(HIDDEN_TILE)
  })

  it('does nothing when the self-view is not up in the tile', () => {
    render(<Tile on={false} live />)
    flush()
    expect(frames).toEqual([])
  })

  it('cuts a hole for a menu over the picture, and hides under a dialog over the window', () => {
    render(<Tile on live />)
    flush()
    const menu = document.createElement('div')
    document.body.appendChild(menu)
    let h: ReturnType<typeof claimBrowserOverlay> | null = null
    act(() => {
      h = claimBrowserOverlay({ kind: 'menu', area: { x: 300, y: 50, width: 200, height: 120 }, element: menu })
    })
    flush()
    expect(frames.at(-1)?.holes).toContainEqual({ x: 300, y: 50, w: 200, h: 120, radius: 0 })
    act(() => h?.release())
    act(() => void claimBrowserOverlay({ kind: 'modal', area: 'fullscreen', element: menu }))
    flush()
    expect(frames.at(-1)).toEqual(HIDDEN_TILE)
    menu.remove()
  })

  it('follows a layout animation every frame while it runs', () => {
    render(<Tile on live />)
    flush()
    let release = (): void => {}
    act(() => {
      const h = claimBrowserOverlay({ kind: 'motion', area: 'fullscreen' })
      release = () => h.release()
    })
    act(() => rafs.splice(0).forEach((f) => f()))
    expect(rafs.length).toBe(1)
    act(() => rafs.splice(0).forEach((f) => f()))
    expect(rafs.length).toBe(1)
    act(() => release())
    flush()
    expect(rafs.length).toBe(0)
    expect(frames.at(-1)?.visible).toBe(true)
  })

  it('when the newest tile goes, the one before takes your picture back', () => {
    const a = render(<Tile on live left={100} />)
    flush()
    const b = render(<Tile on live left={600} />)
    flush()
    expect(frames.at(-1)).toMatchObject({ x: 600 })
    b.unmount()
    flush()
    expect(frames.at(-1)).toMatchObject({ visible: true, x: 100 })
    a.unmount()
    expect(frames.at(-1)).toEqual(HIDDEN_TILE)
  })

  it('follows a fade in the tile\u2019s surface every frame until it ends or is cancelled', () => {
    render(<Tile on live />)
    flush()
    const scope = screen.getByTestId('tile')
    act(() => void scope.dispatchEvent(new Event('transitionrun', { bubbles: true })))
    act(() => rafs.splice(0).forEach((f) => f()))
    expect(rafs.length).toBe(1)
    act(() => rafs.splice(0).forEach((f) => f()))
    expect(rafs.length).toBe(1)
    act(() => void scope.dispatchEvent(new Event('transitioncancel', { bubbles: true })))
    flush()
    expect(rafs.length).toBe(0)
  })

  it('follows a fade-in with no events (a running animation on an ancestor) until it is done', () => {
    let running = true
    const anim = { get playState() { return running ? 'running' : 'finished' } } as unknown as Animation
    // jsdom has no Web Animations: the fade the corner card runs on mount.
    Object.defineProperty(Element.prototype, 'getAnimations', { configurable: true, value: () => [anim] })
    try {
      render(<Tile on live />)
      act(() => rafs.splice(0).forEach((f) => f()))
      expect(rafs.length).toBe(1)
      running = false
      act(() => rafs.splice(0).forEach((f) => f()))
      expect(rafs.length).toBe(0)
    } finally {
      Reflect.deleteProperty(Element.prototype, 'getAnimations')
    }
  })

  it('only the last tile mounted draws your picture', () => {
    const a = render(<Tile on live left={100} />)
    flush()
    const b = render(<Tile on live left={600} />)
    flush()
    expect(frames.at(-1)).toMatchObject({ x: 600 })
    a.unmount()
    expect(frames.at(-1)).toMatchObject({ x: 600 })
    b.unmount()
    expect(frames.at(-1)).toEqual(HIDDEN_TILE)
  })
})

// ── The tile itself ─────────────────────────────────────────────────────

const mine: VideoTile = {
  key: 'local:camera',
  memberId: 'me',
  self: true,
  source: 'camera',
  name: 'You',
  state: 'live',
  speaking: false,
  audioMuted: false,
  mirrored: true,
  large: false,
  paused: null,
} as unknown as VideoTile

describe('your camera tile in-tile', () => {
  function controller() {
    return createVideoController({
      loadEngine: async () => new FakeVideoEngine(),
      webCodecs: fakeWebCodecs,
      watchBox: (_el, onBox) => {
        onBox({ width: 160, height: 90, visible: true })
        return () => undefined
      },
      devicePixelRatio: () => 1,
      surfaceFor: () => new RecordingSurface(),
      loadPrefs: () => ({ cameraId: null }),
      savePrefs: () => undefined,
      toast: () => undefined,
      now: () => Date.now(),
    })
  }

  it('keeps its name chip as a hole, opens no sink, and never says it is elsewhere', () => {
    const ctl = controller()
    act(() => useNativeSelfView.setState({ available: true, showing: true, reason: null, tile: true, window: 'main' }))
    render(<VideoTileView tile={mine} ctl={ctl} corner={<span>0:12</span>} />)
    const t = screen.getByTestId('video-tile')
    expect(t.dataset.nativeSelf).toBe('tile')
    expect(within(t).getByTestId('video-tile-label').hasAttribute('data-native-self-hole')).toBe(true)
    expect(within(t).getByTestId('video-tile-corner').hasAttribute('data-native-self-hole')).toBe(true)
    expect(within(t).queryByText('Your camera is in its own window')).toBeNull()
    expect(ctl.sinks().map((x) => x.track)).not.toContain('local:camera')
    act(() => useNativeSelfView.setState({ available: false, showing: false, reason: null, tile: false, window: null }))
  })
})

// ── What the page draws in and around the tile ──────────────────────────

function place(el: Element, r: { left: number; top: number; width: number; height: number }): void {
  ;(el as HTMLElement).getBoundingClientRect = () => ({ ...r, right: r.left + r.width, bottom: r.top + r.height, x: r.left, y: r.top }) as DOMRect
}

function tileDom(): { scope: HTMLElement; tile: HTMLElement; media: HTMLElement; buttons: HTMLElement } {
  const scope = document.createElement('div')
  scope.setAttribute('data-native-self-scope', '')
  const tile = document.createElement('div')
  const media = document.createElement('div')
  const buttons = document.createElement('div')
  buttons.setAttribute('data-native-self-hole', '')
  tile.appendChild(media)
  scope.append(tile, buttons)
  document.body.appendChild(scope)
  place(media, { left: 100, top: 100, width: 320, height: 180 })
  place(buttons, { left: 360, top: 106, width: 54, height: 24 })
  return { scope, tile, media, buttons }
}

describe('measuring', () => {
  afterEach(() => {
    resetAppZoomForTest()
    document.body.innerHTML = ''
  })

  it('in WebKit 17 and 18 under the app zoom, turns CSS px into window px', () => {
    const { tile, media } = tileDom()
    applyAppZoomForOlderWebKitTest(1.5)
    expect(boxScale()).toBe(1)
    media.style.borderTopLeftRadius = '8px'
    const f = measureTile(media, tile)
    expect(f.radius).toBe(12)
    expect(f).toMatchObject({ visible: true, x: 150, y: 150 })
    // Clipped by the window (window px): jsdom's 1024 x 768.
    expect(f.w).toBe(480)
    expect(f.h).toBe(270)
    expect(f.holes[0]).toEqual({ x: 540, y: 159, w: 81, h: 36, radius: 0 })
  })

  it('in WebKit 26 and later, whose boxes are window px already, leaves them as they are', () => {
    const { tile, media } = tileDom()
    applyAppZoomForTest(1.5)
    expect(measureTile(media, tile)).toMatchObject({ visible: true, x: 100, y: 100, w: 320, h: 180 })
  })

  it('cuts holes for what sits beside the tile in its surface, only while they show', () => {
    const { tile, media, buttons } = tileDom()
    expect(measureTile(media, tile).holes).toEqual([{ x: 360, y: 106, w: 54, h: 24, radius: 0 }])
    // Expand and Pop out show on hover only.
    buttons.style.opacity = '0'
    expect(measureTile(media, tile).holes).toEqual([])
  })

  it('hides while the tile is hidden by style (the floating tile under something)', () => {
    const { scope, tile, media } = tileDom()
    scope.style.visibility = 'hidden'
    expect(measureTile(media, tile)).toBe(HIDDEN_TILE)
    scope.style.visibility = ''
    scope.style.opacity = '0'
    expect(measureTile(media, tile)).toBe(HIDDEN_TILE)
  })

  it('hit-tests the visible middle in window px, at 150 % on older WebKit too', () => {
    const { tile, media } = tileDom()
    const scrim = document.createElement('div')
    document.body.appendChild(scrim)
    let h: ReturnType<typeof claimBrowserOverlay> | null = null
    act(() => {
      h = claimBrowserOverlay({ kind: 'modal', area: 'fullscreen', element: scrim })
    })
    applyAppZoomForOlderWebKitTest(1.5)
    const asked: Array<[number, number]> = []
    measureTile(media, tile, window, (x, y) => {
      asked.push([x, y])
      return media
    })
    // The box is (150, 150, 480, 270) in window px: its middle.
    expect(asked).toEqual([[390, 285]])
    act(() => h?.release())
  })

  it('a tile mostly scrolled away is hit-tested where it still shows', () => {
    const { scope, tile, media } = tileDom()
    // A scrolling list shows only the tile's top 40 px.
    const list = document.createElement('div')
    list.style.overflow = 'auto'
    place(list, { left: 0, top: 0, width: 1000, height: 140 })
    document.body.appendChild(list)
    list.appendChild(scope)
    const scrim = document.createElement('div')
    document.body.appendChild(scrim)
    let h: ReturnType<typeof claimBrowserOverlay> | null = null
    act(() => {
      h = claimBrowserOverlay({ kind: 'modal', area: 'fullscreen', element: scrim })
    })
    // The page answers with the tile only where the tile shows.
    const f = measureTile(media, tile, window, (x, y) => (y < 140 && x >= 100 && x < 420 ? media : null))
    expect(f).toMatchObject({ visible: true, x: 100, y: 100, w: 320, h: 40 })
    act(() => h?.release())
  })

  it('under the full-screen call, a menu over the tile is a hole, never a reason to hide it', () => {
    const { tile, media } = tileDom()
    const scrim = document.createElement('div')
    const menu = document.createElement('div')
    document.body.append(scrim, menu)
    let s: ReturnType<typeof claimBrowserOverlay> | null = null
    let m: ReturnType<typeof claimBrowserOverlay> | null = null
    act(() => {
      s = claimBrowserOverlay({ kind: 'modal', area: 'fullscreen', element: scrim })
      m = claimBrowserOverlay({ kind: 'menu', area: { x: 200, y: 150, width: 120, height: 80 }, element: menu })
    })
    const f = measureTile(media, tile, window, () => menu)
    expect(f.visible).toBe(true)
    expect(f.holes).toContainEqual({ x: 200, y: 150, w: 120, h: 80, radius: 0 })
    // Something see-through over it (the hit lands on a wrapper of the
    // tile): the view can't tell what shows, so it hides.
    expect(measureTile(media, tile, window, () => document.body)).toBe(HIDDEN_TILE)
    act(() => {
      s?.release()
      m?.release()
    })
  })

  it('a full-window overlay hides it only when it is what shows at the tile', () => {
    const { tile, media } = tileDom()
    const scrim = document.createElement('div')
    document.body.appendChild(scrim)
    let h: ReturnType<typeof claimBrowserOverlay> | null = null
    act(() => {
      h = claimBrowserOverlay({ kind: 'modal', area: 'fullscreen', element: scrim })
    })
    // The full-screen call: the tile is above its own scrim.
    expect(measureTile(media, tile, window, () => media).visible).toBe(true)
    // A dialog over the call: the scrim is on top.
    expect(measureTile(media, tile, window, () => scrim)).toBe(HIDDEN_TILE)
    expect(measureTile(media, tile, window, () => null)).toBe(HIDDEN_TILE)
    act(() => h?.release())
  })
})

// ── The full-screen call ────────────────────────────────────────────────

describe('the full-screen call', () => {
  afterEach(() => {
    act(() => useNativeSelfView.setState({ available: false, showing: false, reason: null, tile: false, window: null }))
    act(() => shrinkCall())
    vi.restoreAllMocks()
  })

  it('keeps your picture in your tile above the call\u2019s own scrim', async () => {
    const engine = new FakeVideoEngine()
    engine.tracks = [fakeTrack('7')]
    const ctl = createVideoController({
      loadEngine: async () => engine,
      webCodecs: fakeWebCodecs,
      watchBox: (_el, onBox) => {
        onBox({ width: 160, height: 90, visible: true })
        return () => undefined
      },
      devicePixelRatio: () => 1,
      surfaceFor: () => new RecordingSurface(),
      loadPrefs: () => ({ cameraId: null }),
      savePrefs: () => undefined,
      toast: () => undefined,
      now: () => Date.now(),
    })
    await act(async () => {
      ctl.setActive({ enabled: true, inCall: true })
      await new Promise((r) => setTimeout(r, 0))
    })
    await act(async () => ctl.setCamera(true))
    const people = [
      { memberId: 'me', isSelf: true, user: 'You', speaking: false, muted: false },
      { memberId: '7', user: 'Ada', speaking: false, muted: false },
    ]
    const call = {
      hostKey: 'sew',
      serverLabel: 'sew',
      roomId: 'room-1',
      roomName: 'Standup',
      callId: 'call-1',
      phase: 'connected',
      muted: false,
      deafened: false,
      speakDenied: false,
      serverMuted: false,
      micDenied: false,
      relayOnly: true,
      connectedAt: Date.now(),
      participants: people,
      recording: null,
      recordingNotice: null,
      recordingPerms: null,
      recordingControls: null,
    } as unknown as VoiceCall
    const actions = { setMuted: () => {}, setDeafened: () => {}, leave: async () => {} } as unknown as CallControlsProps['actions']
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      const r = this.dataset.testid === 'video-tile-media' ? { left: 100, top: 100, width: 320, height: 180 } : { left: 0, top: 0, width: 0, height: 0 }
      return { ...r, right: r.left + r.width, bottom: r.top + r.height, x: r.left, y: r.top } as DOMRect
    })
    act(() => useNativeSelfView.setState({ available: true, showing: true, reason: null, tile: true, window: 'main' }))
    act(() => expandCall())
    render(<CallExpanded call={call} video={ctl} actions={actions} />)
    const mineMedia = (): HTMLElement => {
      const t = document.querySelector('[data-native-self="tile"] [data-testid="video-tile-media"]')
      if (!(t instanceof HTMLElement)) throw new Error('your tile is not in-tile')
      return t
    }
    expect(screen.getByTestId('call-expanded-scrim')).toBeTruthy()
    // What the person sees at the tile: the tile, above the scrim.
    const asked: Array<[number, number]> = []
    Object.defineProperty(document, 'elementFromPoint', {
      configurable: true,
      value: (x: number, y: number) => {
        asked.push([x, y])
        return mineMedia()
      },
    })
    flush()
    expect(asked.at(-1)).toEqual([260, 190])
    expect(frames.at(-1)).toMatchObject({ visible: true, x: 100, y: 100, w: 320, h: 180 })
    // A dialog over the full-screen call: its scrim is on top.
    Object.defineProperty(document, 'elementFromPoint', { configurable: true, value: () => screen.getByTestId('call-expanded-scrim') })
    act(() => void window.dispatchEvent(new Event('resize')))
    flush()
    expect(frames.at(-1)).toEqual(HIDDEN_TILE)
    Reflect.deleteProperty(document, 'elementFromPoint')
  })
})
