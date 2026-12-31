import { useState } from 'react'
import { Play, Square, Activity, ChartNoAxesColumn, Info } from 'lucide-react'
import type { PageProps } from './types'
import { Range, Empty, Message } from './ui'
import { describe, pct } from './domain'
import { Frames } from './Frames'
import { RenderTrial } from './RenderTrial'

export function Benchmark({ data, t, change }: PageProps) {
  const b = data.benchmark
  const [cpu, setCpu] = useState(Math.max(1, Math.min(8, Math.floor(180 / data.platform.cores))))
  const [sending, setSending] = useState(false)
  const [render, setRender] = useState(false)
  const busy = b.active
  const result = b.last
  const begin = async () => {
    setSending(true)
    await change({ type: 'startBenchmark', cpu })
    setSending(false)
  }
  const progress = Math.min(100, (b.first ? 50 : 0) + Math.min(49, b.elapsedMs / 80))
  const rows = result
    ? [
        {
          label: t('平均 CPU 占用', 'Average CPU'),
          a: result.baseline.cpu,
          b: result.scheduled.cpu,
          fmt: pct,
        },
        {
          label: t('计算吞吐量', 'Throughput'),
          a: result.baseline.opsPerSec,
          b: result.scheduled.opsPerSec,
          fmt: (v: number) => (v / 1e6).toFixed(1) + ' M/s',
        },
        {
          label: t('计时唤醒延迟 P95', 'Timer delay p95'),
          a: result.baseline.jitterMs,
          b: result.scheduled.jitterMs,
          fmt: (v: number) => v.toFixed(3) + ' ms',
        },
        {
          label: t('测试时长', 'Elapsed time'),
          a: result.baseline.elapsedMs,
          b: result.scheduled.elapsedMs,
          fmt: (v: number) => (v / 1000).toFixed(2) + ' s',
        },
        ...(result.baseline.peakMib || result.scheduled.peakMib
          ? [
              {
                label: t('峰值内存', 'Peak memory'),
                a: result.baseline.peakMib,
                b: result.scheduled.peakMib,
                fmt: (v: number) => v + ' MiB',
              },
            ]
          : []),
      ]
    : []
  return (
    <>
      <div className="panel block">
        <div className="section-head">
          <h2>{t('本机调度对比', 'Local A/B benchmark')}</h2>
          <div className="push">
            {b.active ? (
              <button
                className="button danger-outline"
                onClick={() => void change({ type: 'cancelBenchmark' })}
              >
                <Square />
                {t('停止测试', 'Stop test')}
              </button>
            ) : (
              <button className="button primary" onClick={() => void begin()} disabled={busy || sending}>
                <Play />
                {t('开始测试', 'Run comparison')}
              </button>
            )}
          </div>
        </div>
        <p className="help">
          {t(
            '对同一计算负载运行两轮，每轮约 4 秒。第一轮不限速，第二轮使用下面的 CPU 上限。最多占用 4 个逻辑核心。',
            'Two runs of the same workload, about four seconds each, using up to four logical cores. The first runs without a CPU cap, the second uses your limit.',
          )}
        </p>
        {b.active ? (
          <div className="progress-line">
            <span>
              <Activity />
              {b.first ? t('第二轮 · 限速', 'Pass 2 · Capped') : t('第一轮 · 基线', 'Pass 1 · Baseline')}
            </span>
            <progress max="100" value={progress} />
          </div>
        ) : (
          <div className="budget-row">
            <label>{t('测试上限', 'Test CPU cap')}</label>
            <Range value={cpu} set={setCpu} label={t('测试 CPU 上限', 'Test CPU limit')} max={99} />
            <strong>{cpu}%</strong>
          </div>
        )}
        <label className="inline render-option">
          <input
            type="checkbox"
            checked={render}
            disabled={busy || sending}
            onChange={(e) => setRender(e.target.checked)}
          />
          {t('同时测试前台渲染', 'Measure foreground rendering')}
        </label>
        {render && <RenderTrial t={t} active={b.active} result={result} background={data.background} />}
        {b.error && <Message error>{describe(b.error, t)}</Message>}
      </div>
      <div className="section-head">
        <h2>{t('最近一次结果', 'Latest result')}</h2>
        {result && (
          <small className="push">
            {new Date(result.at).toLocaleString()} · {describe(result.backend, t)}
          </small>
        )}
      </div>
      <div className="panel table-panel">
        {!result ? (
          <Empty
            icon={ChartNoAxesColumn}
            title={b.active ? t('正在测量', 'Measuring') : t('暂无测试结果', 'No results yet')}
            body={t(
              '完成两轮测试后显示真实测量数据。',
              'Measurements appear after both passes complete.',
            )}
          />
        ) : (
          <table className="bench-table">
            <thead>
              <tr>
                <th>{t('指标', 'Metric')}</th>
                <th>{t('不限速', 'Baseline')}</th>
                <th>
                  {t('限速', 'Capped')} {result.cpuLimit}%
                </th>
                <th>{t('变化', 'Change')}</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((r) => (
                <tr key={r.label}>
                  <td>{r.label}</td>
                  <td>
                    {r.fmt(r.a)}
                    <progress value={r.a} max={Math.max(r.a, r.b, 0.001)} />
                  </td>
                  <td>
                    {r.fmt(r.b)}
                    <progress value={r.b} max={Math.max(r.a, r.b, 0.001)} />
                  </td>
                  <td>
                    {r.a
                      ? (r.b - r.a > 0 ? '+' : '') + (((r.b - r.a) * 100) / r.a).toFixed(1) + '%'
                      : '—'}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
      <div className="rule-hints">
        {data.platform.platform === 'windows' && (
          <span>
            <Info />
            {t(
              '上限按 Windows 处理器周期设置。实测占用按 CPU 时间计算，可能高于或低于设定值。',
              'Windows enforces a cycle budget. Measured CPU time may be higher or lower than the configured percentage.',
            )}
          </span>
        )}
        <span>
          <Info />
          {t(
            '延迟由测试负载外的计时器测得。它不能代表游戏帧率或真实键鼠响应。请在其他负载相近时重复测试。',
            'The timer runs outside the test workload. It does not measure game FPS or input latency. Repeat under similar background load.',
          )}
        </span>
      </div>
      <Frames t={t} />
    </>
  )
}
