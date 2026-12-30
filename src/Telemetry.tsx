import { useMemo, useState, useId } from 'react'
import { Cpu, MemoryStick, Layers, Clipboard, Activity } from 'lucide-react'
import type { Reading, Snapshot, T } from './types'
import { clock, pair, pct, size } from './domain'

type Metric = 'cpu' | 'ram'
type Point = { at: number; cpu: number; ram: number }
const percent = (r: Reading, agents: boolean): Point => ({
  at: r.at,
  cpu: agents ? r.agentCpu : r.cpu,
  ram: r.totalMib ? ((agents ? r.agentMib : r.usedMib) * 100) / r.totalMib : 0,
})

export function Telemetry({ data, t, agents = false }: { data: Snapshot; t: T; agents?: boolean }) {
  const [minutes, setMinutes] = useState(1)
  const [hidden, setHidden] = useState<Metric | null>(null)
  const [hover, setHover] = useState<number | null>(null)
  const r = data.reading
  const id = useId()
  const end = r.at || Date.now()
  const duration = minutes * 60000
  const start = end - duration
  const points = useMemo(
    () => data.history.filter((v) => v.at >= start && v.at <= end).map((v) => percent(v, agents)),
    [data.history, start, end, agents],
  )
  const groups = useMemo(() => {
    const segments: Point[][] = []
    for (const p of points) {
      const group = segments.at(-1)
      if (!group || p.at - group[group.length - 1].at > Math.max(12500, data.sampleMs * 1.85))
        segments.push([p])
      else group.push(p)
    }
    return segments
  }, [points, data.sampleMs])
  const x = (p: Point) => (100 * (p.at - start)) / duration
  const y = (v: number) => 100 - Math.max(0, Math.min(100, v))
  const nearest =
    hover !== null && points.length
      ? points.reduce((best, p) => (Math.abs(x(p) - hover) < Math.abs(x(best) - hover) ? p : best))
      : null
  const active = data.plan.entries.filter(
    (x) => x.priority || x.memoryPriority || x.residentMib != null || x.state === 'manual',
  )
  const readings = [
    {
      icon: Cpu,
      tone: 'blue',
      label: agents ? 'AI CPU' : t('系统 CPU', 'System CPU'),
      value: data.ready ? pct(agents ? r.agentCpu : r.cpu) : '—',
    },
    {
      icon: MemoryStick,
      tone: 'green',
      label: agents ? t('AI 内存', 'AI memory') : t('系统内存', 'System memory'),
      value: agents ? size(r.agentMib) : pair(r.usedMib, r.totalMib),
    },
    {
      icon: Layers,
      tone: 'violet',
      label: t('AI 进程', 'AI processes'),
      value: data.ready ? data.rows.length : '—',
    },
    { icon: Clipboard, tone: 'gold', label: t('调度中', 'Adjusted'), value: active.length },
  ]
  if (agents)
    return (
      <div className="tree-summary">
        {readings.map(({ icon: Icon, label, tone, value }) => (
          <div key={label}>
            <Icon className={tone} />
            <span>{label}</span>
            <strong>{value}</strong>
          </div>
        ))}
      </div>
    )
  return (
    <section className="panel telemetry" aria-label={t('历史资源占用', 'Resource history')}>
      <div className="metrics">
        {readings.map(({ icon: Icon, label, tone, value }) => (
          <div key={label} className="metric">
            <div className="metric-label">
              <Icon className={tone} />
              {label}
            </div>
            <strong className={tone === 'green' ? 'mem-value' : ''}>{value}</strong>
          </div>
        ))}
      </div>
      <div className="legend-bar">
        <div className="legend">
          {(['cpu', 'ram'] as const).map((k) => (
            <button
              type="button"
              key={k}
              aria-pressed={hidden !== k}
              onClick={() => setHidden(hidden === k ? null : k)}
            >
              <i className={k} />
              {k === 'cpu' ? 'CPU' : t('内存', 'Memory')}
            </button>
          ))}
        </div>
        <div className="segments small">
          {[1, 5, 15].map((n) => (
            <button
              key={n}
              aria-pressed={n === minutes}
              onClick={() => {
                setMinutes(n)
                setHover(null)
              }}
            >
              {n + t(' 分钟', ' min')}
            </button>
          ))}
        </div>
      </div>
      <div className="chart">
        <div aria-hidden className="axis-y">
          {[100, 80, 60, 40, 20, 0].map((n) => (
            <span key={n}>{n}%</span>
          ))}
        </div>
        <div
          className="chart-inner"
          role="img"
          aria-label={
            t('最近', 'Last ') + minutes + t(' 分钟 CPU 和内存曲线', ' minutes of CPU and memory use')
          }
          onPointerLeave={() => setHover(null)}
          onPointerMove={(e) => {
            const b = e.currentTarget.getBoundingClientRect()
            setHover((100 * (e.clientX - b.left)) / b.width)
          }}
        >
          <div className="grids" aria-hidden>
            {[0, 1, 2, 3, 4, 5].map((i) => (
              <div key={i} />
            ))}
          </div>
          <svg preserveAspectRatio="none" viewBox="0 0 100 100" aria-hidden>
            <defs>
              <linearGradient id={id} x1="0%" y1="0%" x2="0%" y2="100%">
                <stop offset="0%" stopColor="#1066ff" stopOpacity=".22" />
                <stop offset="100%" stopColor="#1066ff" stopOpacity=".015" />
              </linearGradient>
            </defs>
            {(['cpu', 'ram'] as const)
              .filter((k) => k !== hidden)
              .map((k) =>
                groups.map((g) => {
                  const line = g.map((p) => x(p).toFixed(3) + ',' + y(p[k]).toFixed(3)).join(' ')
                  return (
                    <g key={k + g[0].at}>
                      {k === 'cpu' && (
                        <polygon
                          fill={'url(#' + id + ')'}
                          points={x(g[0]) + ',100 ' + line + ' ' + x(g[g.length - 1]) + ',100'}
                        />
                      )}
                      <polyline
                        points={line}
                        fill="none"
                        stroke={k === 'cpu' ? '#095dfc' : '#00bf8c'}
                        strokeWidth="2.25"
                        vectorEffect="non-scaling-stroke"
                        strokeLinejoin="round"
                        strokeLinecap="round"
                      />
                    </g>
                  )
                }),
              )}
          </svg>
          {points.length === 1 &&
            (['cpu', 'ram'] as const)
              .filter((k) => k !== hidden)
              .map((k) => (
                <b
                  key={k}
                  className={'point ' + k}
                  style={{ left: x(points[0]) + '%', top: y(points[0][k]) + '%' }}
                />
              ))}
          {nearest && (
            <div className="cursor" style={{ left: x(nearest) + '%' }}>
              <div className={'chart-tip ' + (x(nearest) > 64 ? 'left' : '')}>
                <strong>{clock(nearest.at)}</strong>
                <span>CPU {pct(nearest.cpu)}</span>
                <span>
                  {t('内存', 'Memory')} {pct(nearest.ram)}
                </span>
              </div>
            </div>
          )}
          {points.length === 0 && (
            <div className="chart-pending">
              <Activity />
              {t('正在采样', 'Sampling')}
            </div>
          )}
          <div className="axis-x">
            {Array.from({ length: 7 }, (_, i) => (
              <span key={i}>{clock(start + (i * duration) / 6)}</span>
            ))}
          </div>
        </div>
      </div>
    </section>
  )
}
