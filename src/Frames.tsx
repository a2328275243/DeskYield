import { useState, useRef, useEffect } from 'react'
import { FileChartColumn, X } from 'lucide-react'
import { comparableFiles, type FrameStats, type FrameFile } from './frameData'
import type { T } from './types'
import { describe } from './domain'
import { Message } from './ui'

interface Pair {
  t: T
  a: FrameStats
  b: FrameStats
  first: string
  second: string
}
export function FrameComparison({ t, a, b, first, second }: Pair) {
  const rows: [keyof FrameStats, string, string, number][] = [
    ['fps', t('平均帧率', 'Average FPS'), ' FPS', 1],
    ['low', '1% low', ' FPS', 1],
    ['p95', t('帧间隔 P95', 'Frame time p95'), ' ms', 2],
    ['p99', t('帧间隔 P99', 'Frame time p99'), ' ms', 2],
    ['over33', t('超过 33.33 ms', 'Over 33.33 ms'), '%', 2],
    ['frames', t('有效间隔数', 'Sample count'), '', 0],
    ['seconds', t('样本时长', 'Duration'), ' s', 2],
  ]
  return (
    <div className="table-panel frame-comparison">
      <table>
        <thead>
          <tr>
            <th>{t('指标', 'Metric')}</th>
            <th>{first}</th>
            <th>{second}</th>
            <th>{t('变化', 'Change')}</th>
          </tr>
        </thead>
        <tbody>
          {rows.map(([key, label, unit, n]) => {
            const delta = b[key] - a[key]
            const isShare = key === 'over33'
            const raw = isShare ? delta : a[key] ? (delta / a[key]) * 100 : null
            const change = raw === null ? null : Number(raw.toFixed(isShare ? 2 : 1))
            return (
              <tr key={key}>
                <td>{label}</td>
                <td>{a[key].toFixed(n) + unit}</td>
                <td>{b[key].toFixed(n) + unit}</td>
                <td>
                  {key === 'seconds' || key === 'frames' || change === null
                    ? '—'
                    : (change > 0 ? '+' : '') +
                      change.toFixed(isShare ? 2 : 1) +
                      (isShare ? t(' 个百分点', ' pp') : '%')}
                </td>
              </tr>
            )
          })}
        </tbody>
      </table>
      <small className="help">
        {t(
          '1% low 按最慢 1% 的平均帧间隔换算。帧率越高越好，帧间隔和慢帧占比越低越好。',
          '1% low uses the mean duration of the slowest 1% of frames. Prefer higher FPS, shorter frame times and fewer slow frames.',
        )}
      </small>
    </div>
  )
}

function Picker({
  t,
  label,
  file,
  set,
}: {
  t: T
  label: string
  file: FrameFile | null
  set: (file: FrameFile | null) => void
}) {
  const worker = useRef<Worker | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, fail] = useState('')
  useEffect(() => () => worker.current?.terminate(), [])
  function load(pick: File | null) {
    worker.current?.terminate()
    worker.current = null
    set(null)
    setBusy(false)
    fail('')
    if (!pick) return
    if (!pick.size || pick.size > 16 * 1024 * 1024) {
      fail('frameSize')
      return
    }
    try {
      const task = new Worker(new URL('./frameWorker.ts', import.meta.url), { type: 'module' })
      worker.current = task
      setBusy(true)
      const finish = ({ file, error }: { file?: FrameFile; error?: string }) => {
        if (worker.current !== task) return
        task.terminate()
        worker.current = null
        setBusy(false)
        if (file) set(file)
        else fail(error || 'frameRead')
      }
      task.onmessage = (e) => finish(e.data)
      task.onerror = (e) => {
        e.preventDefault()
        finish({})
      }
      task.onmessageerror = () => finish({})
      task.postMessage(pick)
    } catch {
      worker.current?.terminate()
      worker.current = null
      setBusy(false)
      fail('frameRead')
    }
  }
  return (
    <div className="frame-picker">
      <label className="button">
        <FileChartColumn />
        {label}
        <input
          type="file"
          aria-label={label}
          accept=".csv,text/csv"
          onChange={(e) => {
            const input = e.currentTarget
            if (input.files?.length) load(input.files[0])
            input.value = ''
          }}
        />
      </label>
      {(file || busy || error) && (
        <button
          type="button"
          className="button icon"
          aria-label={t('清除', 'Clear') + ' ' + label}
          onClick={() => load(null)}
        >
          <X />
        </button>
      )}
      <div aria-live="polite">
        {busy && <small>{t('正在读取…', 'Reading…')}</small>}
        {file && (
          <small>
            {file.label} · {file.app || t('未提供应用名', 'App unspecified')} · {file.metric} ·{' '}
            {file.stats.frames} {t('个间隔', 'intervals')}
            {file.rejected > 0 &&
              t('，已略过 ' + file.rejected + ' 行', ', skipped ' + file.rejected + ' rows')}
          </small>
        )}
        {error && <Message error>{describe(error, t)}</Message>}
      </div>
    </div>
  )
}

export function Frames({ t }: { t: T }) {
  const [a, first] = useState<FrameFile | null>(null)
  const [b, second] = useState<FrameFile | null>(null)
  return (
    <details className="panel client-scope frame-files">
      <summary>{t('对比游戏帧时间 CSV', 'Compare game frame captures')}</summary>
      <p className="help">
        {t(
          '在同一游戏、场景和画质下，分别导入关闭与开启调度的两份 CSV。每份保留一个进程和一条交换链，至少 100 个有效间隔，最多 16 MiB、20 万行。',
          'Import two CSVs from the same game, scene and settings, with scheduling off and on. Filter each to one process and one swap chain. Use 100+ intervals, up to 16 MiB and 200,000 rows per file.',
        )}
      </p>
      <p className="help">
        {t(
          '支持以毫秒计的 MsBetweenPresents、FrameTimeMs、FrameTime 或 MsBetweenDisplayChange 列。只在本机内存中处理，离开此页即清除。',
          'Use MsBetweenPresents, FrameTimeMs, FrameTime or MsBetweenDisplayChange in milliseconds. Data stays in local memory and is cleared when leaving the page.',
        )}
      </p>
      <div className="frame-inputs">
        <Picker t={t} label={t('关闭调度 · CSV', 'Scheduling off · CSV')} file={a} set={first} />
        <Picker t={t} label={t('开启调度 · CSV', 'Scheduling on · CSV')} file={b} set={second} />
      </div>
      {a &&
        b &&
        (comparableFiles(a, b) ? (
          <>
            {!a.app && (
              <Message>
                {t(
                  '文件没有应用名称，请自行确认两份记录来自同一游戏。',
                  'Application name missing. Confirm that both captures belong to the same game.',
                )}
              </Message>
            )}
            <FrameComparison
              t={t}
              a={a.stats}
              b={b.stats}
              first={t('关闭调度', 'Off')}
              second={t('开启调度', 'On')}
            />
          </>
        ) : (
          <Message error>
            {t(
              '应用名称或帧间隔列不同，无法直接比较。',
              'Application names or frame metrics differ. Choose matching captures.',
            )}
          </Message>
        ))}
    </details>
  )
}
