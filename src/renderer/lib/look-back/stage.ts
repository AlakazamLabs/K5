// The stage of "Your 2026": one canvas over the whole window, the agents that
// stay on it from scene to scene, and the change of scene. It draws only while
// the look back is open; with reduced motion it draws once per change and
// nothing moves.

import { appZoom, cssViewport } from '@/lib/app-zoom'
import { CREAM, drawAgent, type Ctx, type Tone } from './blocks'
import { PLAIN_TONE, deeper } from './brand-tone'
import type { LookBackDoc, SceneId } from './doc'
import type { PictureLook } from './board'
import { SCENES, ease, scatter, type Frame, type Rect, type Scene } from './scenes'

export const LIGHT_INK = '#1C1310'

/** The colours of a scene in the app's theme. */
export function sceneColours(id: SceneId, dark: boolean): { ground: string; ink: string; dark: boolean } {
  const s = SCENES[id]
  const isDark = s.dark === true || dark
  return { ground: s.ground[isDark ? 1 : 0], ink: isDark ? CREAM : LIGHT_INK, dark: isDark }
}
/** Numbers a shade deeper on a light ground. */
export const toneOn = (tone: Tone, dark: boolean): Tone => (dark ? tone : { top: tone.top, bottom: deeper(tone.bottom) })

interface Actor {
  x: number
  y: number
  s: number
  vx: number
  vy: number
  vs: number
  to: { x: number; y: number; s: number } | null
  on: boolean
  asleep: boolean
  lookDown: boolean
}

export interface StageOptions {
  doc: LookBackDoc
  still: boolean
  dark: boolean
  picture: PictureLook
  /** The free room above the words, in window pixels. */
  room: () => Rect
}

/** Far past every entrance. */
const STILL_AT = 60
/** The longest gap caught up in one frame. */
const MOST_GAP = 0.25
const STEP = 1 / 120

export class LookBackStage {
  private readonly actors: Actor[]
  private id: SceneId
  private began = 0
  private last = 0
  private from: { ground: string; back: boolean } | null = null
  private pending = 0
  private pointer: { x: number; y: number } | null = null
  private width = 0
  private height = 0

  constructor(
    private readonly canvas: HTMLCanvasElement,
    private readonly c: Ctx,
    private options: StageOptions,
    first: SceneId,
  ) {
    this.id = first
    this.actors = options.doc.agents.map(() => ({ x: 0, y: 0, s: 0, vx: 0, vy: 0, vs: 0, to: null, on: false, asleep: false, lookDown: false }))
    this.began = performance.now()
    this.resize()
  }

  /** Change to a scene; `back` runs the change the other way. */
  show(id: SceneId, back = false): void {
    if (!this.options.still) this.from = { ground: sceneColours(this.id, this.options.dark).ground, back }
    this.id = id
    this.began = performance.now()
    this.resize()
  }

  update(options: Partial<StageOptions>): void {
    this.options = { ...this.options, ...options }
    this.draw()
  }

  /** Where the figures look; null: wherever they like. */
  lookAt(point: { x: number; y: number } | null): void {
    this.pointer = point
  }

  resize(): void {
    // Everything is drawn in CSS px; the app zoom only makes the pixels finer.
    const dpr = Math.min(2, window.devicePixelRatio || 1) * appZoom()
    const { width, height } = cssViewport()
    this.width = width
    this.height = height
    const [w, h] = [Math.round(this.width * dpr), Math.round(this.height * dpr)]
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w
      this.canvas.height = h
    }
    this.c.setTransform(dpr, 0, 0, dpr, 0, 0)
    this.draw()
  }

  /** Draw at the next frame. */
  draw(): void {
    if (this.pending === 0) this.pending = requestAnimationFrame(this.frame)
  }

  close(): void {
    cancelAnimationFrame(this.pending)
    this.pending = -1
  }

  private readonly frame = (ms: number): void => {
    this.pending = 0
    const { still, doc, dark, picture } = this.options
    const scene = SCENES[this.id]
    const look = sceneColours(this.id, dark)
    const t = still ? STILL_AT : Math.max(0, (ms - this.began) / 1000)
    const f: Frame = {
      c: this.c,
      doc,
      r: this.options.room(),
      width: this.width,
      height: this.height,
      ink: look.ink,
      ground: look.ground,
      tone: toneOn(picture.brand.tone ?? PLAIN_TONE, look.dark),
      still,
      picture,
      now: (i) => this.actors[i] ?? { x: 0, y: 0, s: 0 },
    }
    this.fillGround(look.ground, t)
    this.move(scene, f, t, Math.min(MOST_GAP, Math.max(0, (ms - this.last) / 1000)))
    this.last = ms
    scene.under?.(f, t)
    this.actors.forEach((a, i) => {
      if (!a.on || a.s < 2) return
      const p = this.pointer
      const reach = (v: number): number => Math.max(-1, Math.min(1, v))
      const lookX = still ? 0 : p ? reach((p.x - a.x) / 260) : reach(a.vx / 300)
      const lookY = a.lookDown ? 0.9 : still ? 0 : p ? reach((p.y - a.y + a.s * 0.6) / 260) : reach(a.vy / 400)
      const blink = still ? 0 : Math.max(0, Math.min(1, (Math.sin((ms / 1000) * 1.1 + i * 2.4) - 0.985) / 0.015))
      drawAgent(this.c, doc.agents[i].figure, a.x, a.y, a.s, { lookX, lookY, blink, asleep: a.asleep })
    })
    scene.over?.(f, t)
    if (!still) this.draw()
  }

  private move(scene: Scene, f: Frame, t: number, gap: number): void {
    const [pull, drag] = scene.quick ? [520, 30] : [95, 14]
    this.actors.forEach((a, i) => {
      const place = scene.place(f, i, t)
      if (place) {
        a.to = { x: place.x, y: place.y, s: place.s }
        a.asleep = place.asleep === true
        a.lookDown = place.lookDown === true
      }
      const to = a.to
      if (!to) return
      if (f.still || !a.on) {
        // The first entrance: from above, at full height.
        a.x = to.x
        a.y = f.still ? to.y : -to.s * (1 + scatter(i))
        a.s = to.s
        a.vx = a.vy = a.vs = 0
        a.on = true
        if (f.still) return
      }
      for (let left = gap; left > 0; left -= STEP) {
        const h = Math.min(STEP, left)
        a.vx += (pull * (to.x - a.x) - drag * a.vx) * h
        a.vy += (pull * (to.y - a.y) - drag * a.vy) * h
        a.vs += (pull * (to.s - a.s) - drag * 1.4 * a.vs) * h
        a.x += a.vx * h
        a.y += a.vy * h
        a.s = Math.max(0, a.s + a.vs * h)
      }
    })
  }

  /** The new ground comes in as blocks, corner to corner. */
  private fillGround(ground: string, t: number): void {
    const { c, width, height } = this
    if (!this.from || t > 0.95) {
      this.from = null
      c.fillStyle = ground
      c.fillRect(0, 0, width, height)
      return
    }
    c.fillStyle = this.from.ground
    c.fillRect(0, 0, width, height)
    c.fillStyle = ground
    const z = Math.max(width, height) / 16
    const [nx, ny] = [Math.ceil(width / z), Math.ceil(height / z)]
    for (let y = 0; y < ny; y++) {
      for (let x = 0; x < nx; x++) {
        const delay = (((this.from.back ? nx - 1 - x : x) + y * 0.6) / (nx + ny * 0.6)) * 0.5 + scatter(x * 31 + y * 7) * 0.12
        const p = ease((t - delay) / 0.3)
        if (p <= 0) continue
        const q = z * p + (p >= 1 ? 1 : 0)
        c.fillRect((x + 0.5) * z - q / 2, (y + 0.5) * z - q / 2, q, q)
      }
    }
  }
}
