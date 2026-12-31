import { useEffect, useRef, useState } from 'react'
import type { Comparison, T } from './types'
import { insidePass, type FrameStats } from './frameData'
import { describe } from './domain'
import { Message } from './ui'
import { FrameComparison } from './Frames'

// A repeatable perspective scene. All geometry and timing are local.
function draw(c: CanvasRenderingContext2D, ms: number) {
  const w = c.canvas.width,
    h = c.canvas.height,
    horizon = h * 0.42
  const sec = ms / 1000
  const sky = c.createLinearGradient(0, 0, 0, horizon + 30)
  sky.addColorStop(0, '#101a4b')
  sky.addColorStop(0.65, '#3858a0')
  sky.addColorStop(1, '#ffac89')
  c.fillStyle = sky
  c.fillRect(0, 0, w, h)
  c.fillStyle = '#ffda9c'
  c.beginPath()
  c.arc(0.65 * w, horizon * 0.73, 48, 0, Math.PI * 2)
  c.fill()
  const polygon = (color: string, ...points: number[]) => {
    c.fillStyle = color
    c.beginPath()
    c.moveTo(points[0], points[1])
    for (let i = 2; i < points.length; i += 2) c.lineTo(points[i], points[i + 1])
    c.closePath()
    c.fill()
  }
  for (let layer = 0; layer < 3; layer++) {
    const width = 10 + layer * 7
    const delta = sec * width * (0.12 + layer * 0.1)
    for (let n = -1; n < w / width + 2; n++) {
      const j = n + Math.floor(delta / width)
      const x = n * width - (delta % width)
      const height =
        (28 + 26 * Math.cos(j * 0.43 + layer) + 40 * Math.abs(Math.sin(j * 21.7))) * (1 - layer * 0.19)
      c.fillStyle = ['#4c5495', '#323d77', '#182754'][layer]
      c.fillRect(x, horizon - height, width + 1, height + 2)
      if (layer === 2) {
        for (let k = 1; k < height / 10; k++) {
          c.fillStyle = (k + j) % 3 === 0 ? '#78c4e6' : '#384682'
          c.fillRect(x + 2, horizon - height + 8 * k, 4, 3)
          if ((j + k) % 4 !== 0) c.fillRect(x + 11, horizon - height + 8 * k, 7, 3)
        }
      }
    }
  }
  c.fillStyle = '#192844'
  c.fillRect(0, horizon, w, h - horizon)
  const center = (v: number) => w / 2 + 70 * (1 - v) * Math.sin(sec * 0.55 + v * 1.1)
  const xy = (z: number, l: number): [number, number] => [
    center(z) + l * (12 + w * 0.34 * z),
    horizon + (h - horizon) * z,
  ]
  for (let i = 0; i < 42; i++) {
    const z = i / 42,
      next = (i + 1) / 42
    polygon('#303e64', ...xy(z, -1), ...xy(z, 1), ...xy(next, 1), ...xy(next, -1))
    for (const sign of [-1, 1]) {
      polygon(
        '#65dacf',
        ...xy(z, sign),
        ...xy(next, sign),
        ...xy(next, sign * 0.986),
        ...xy(z, sign * 0.986),
      )
      if (i % 2 === 0)
        polygon(
          '#324678',
          ...xy(z, sign * 1.05),
          ...xy(next, sign * 1.05),
          ...xy(next, sign * 5),
          ...xy(z, sign * 5),
        )
    }
  }
  for (let i = 0; i < 16; i++) {
    const q = ((i + sec * 4) % 16) / 16,
      z = q * q,
      near = (q + 0.025) ** 2
    for (const s of [-1, 1]) {
      polygon(
        '#c7dafa',
        ...xy(z, s * 0.333),
        ...xy(near, s * 0.333),
        ...xy(near, s * 0.348),
        ...xy(z, s * 0.348),
      )
      const [x, y] = xy(z, s * 1.07),
        height = 4 + z * 102
      c.fillStyle = '#10214c'
      c.fillRect(x - 3 * z, y - height, 7 * z, height)
      c.fillStyle = '#68f9e1'
      c.fillRect(x - 5 * z, y - height, 12 * z, 16 * z + 1)
    }
  }
  const car = (x: number, y: number, scale: number, color: string) => {
    c.save()
    c.translate(x, y)
    c.scale(scale, scale)
    c.fillStyle = '#111a38'
    c.beginPath()
    c.ellipse(0, 0, 52, 8, 0, 0, Math.PI * 2)
    c.fill()
    polygon(color, -44, -4, -47, -24, -32, -32, -22, -48, 22, -48, 32, -32, 47, -24, 44, -4)
    polygon('#172853', -27, -31, -18, -44, 18, -44, 27, -31)
    c.fillStyle = '#101b37'
    c.fillRect(-43, -19, 86, 9)
    c.fillStyle = '#ff756d'
    c.fillRect(-40, -18, 22, 6)
    c.fillRect(18, -18, 22, 6)
    c.fillStyle = '#f3fbff'
    c.fillRect(-10, -15, 20, 6)
    c.restore()
  }
  const z = 0.42 + 0.04 * Math.sin(sec)
  const [x, y] = xy(z, -0.66)
  car(x, y, 0.63, '#ffba66')
  const [x2, y2] = xy(0.245, 0.66)
  car(x2, y2, 0.38, '#c2b1f9')
  car(center(0.87) + 12 * Math.sin(sec * 1.6), h - 19, 1.1, '#63d7ff')
}

export function RenderTrial({
  t,
  active,
  result,
  background,
}: {
  t: T
  active: boolean
  result: Comparison | null
  background: boolean
}) {
  const ref = useRef<HTMLCanvasElement>(null)
  const trial = useRef<{ frames: number[]; prior: number; invalid: boolean } | null>(null)
  const [pair, show] = useState<[FrameStats, FrameStats] | null>(null)
  const [error, fail] = useState(false)
  useEffect(() => {
    if (background && trial.current) trial.current.invalid = true
  }, [background])
  useEffect(() => {
    if (!active) {
      const run = trial.current
      trial.current = null
      if (run && result && result.at !== run.prior) {
        try {
          if (run.invalid) throw Error('interrupted')
          show([insidePass(run.frames, result.baseline), insidePass(run.frames, result.scheduled)])
        } catch {
          fail(true)
        }
      }
      return
    }
    const ctx = ref.current?.getContext('2d', { alpha: false })
    if (!ctx) return
    show(null)
    fail(false)
    const run = {
      frames: [] as number[],
      prior: result?.at ?? 0,
      invalid: document.hidden || background,
    }
    trial.current = run
    let id = 0
    const loop = (at: number) => {
      if (run.invalid) return
      if (run.frames.length > 16000) {
        run.invalid = true
        return
      }
      run.frames.push(performance.timeOrigin + at)
      draw(ctx, at)
      id = requestAnimationFrame(loop)
    }
    const hide = () => {
      if (document.hidden) run.invalid = true
    }
    document.addEventListener('visibilitychange', hide)
    id = requestAnimationFrame(loop)
    return () => {
      cancelAnimationFrame(id)
      document.removeEventListener('visibilitychange', hide)
    }
  }, [active, result?.at])
  return (
    <section className="render-trial">
      {active && (
        <canvas
          aria-label={t('前台渲染参考场景', 'Foreground rendering reference scene')}
          ref={ref}
          width={1280}
          height={306}
        />
      )}
      {pair && (
        <>
          <h3>{t('前台参考场景', 'Foreground reference')}</h3>
          <FrameComparison
            t={t}
            a={pair[0]}
            b={pair[1]}
            first={t('不限速', 'Baseline')}
            second={t('限速', 'Capped')}
          />
        </>
      )}
      {error && <Message error>{describe('frameInterrupted', t)}</Message>}
      <small className="help">
        {t(
          '只测本窗口的绘制回调间隔。请保持窗口可见，避免最小化或切页。游戏实测请使用下方 CSV 对比。',
          'Measures this view’s frame callbacks. Keep the view open throughout both runs. Use the CSV comparison below for game captures.',
        )}
      </small>
    </section>
  )
}
