// Frame intervals in milliseconds. One-percent low is the reciprocal of the
// mean duration of the slowest ceil(N/100) frames. Preserve long stalls.
export interface FrameStats {
  frames: number
  fps: number
  low: number
  p95: number
  p99: number
  over33: number
  seconds: number
}
export function summarizeFrames(input: readonly number[]): FrameStats {
  if (input.length < 30 || input.some((n) => !Number.isFinite(n) || n <= 0))
    throw Error('insufficientFrames')
  const sorted = [...input].sort((a, b) => a - b)
  const n = input.length,
    tail = Math.max(1, Math.ceil(n / 100))
  const sum = input.reduce((a, b) => a + b, 0)
  return {
    frames: n,
    fps: (1000 * n) / sum,
    low: (1000 * tail) / sorted.slice(-tail).reduce((a, b) => a + b, 0),
    p95: sorted[Math.ceil(n * 0.95) - 1],
    p99: sorted[Math.ceil(n * 0.99) - 1],
    over33: (100 * sorted.filter((v) => v > 1000 / 30).length) / n,
    seconds: sum / 1000,
  }
}
function fields(line: string): string[] {
  const result: string[] = []
  let quoted = false,
    part = ''
  for (let i = 0; i < line.length; i++) {
    const c = line[i]
    if (c === '"' && quoted && line[i + 1] === '"') {
      part += '"'
      i++
      continue
    }
    if (c === '"') {
      quoted = !quoted
      continue
    }
    if (c === ',' && !quoted) {
      result.push(part.trim())
      part = ''
    } else {
      part += c
    }
  }
  if (quoted) throw Error('frameFormat')
  result.push(part.trim())
  return result
}
export interface FrameFile {
  label: string
  metric: string
  app: string
  stats: FrameStats
  rejected: number
}
export function parseFrames(text: string, label: string): FrameFile {
  if (!text || text.length > 16 * 1024 * 1024) throw Error('frameSize')
  const nl = text.indexOf('\n')
  if (nl < 0 || nl > 16384) throw Error('frameFormat')
  const header = fields(text.slice(0, nl).replace(/^\uFEFF/, '')).map((x) =>
    x.toLowerCase().replace(/[\s_]/g, ''),
  )
  const col = ['msbetweenpresents', 'frametimems', 'frametime', 'msbetweendisplaychange'].find((x) =>
    header.includes(x),
  )
  if (!col || header.filter((x) => x === col).length !== 1) throw Error('frameFormat')
  const pos = header.indexOf(col),
    appIndex = header.indexOf('application'),
    pidIndex = header.indexOf('processid'),
    chainIndex = header.indexOf('swapchainaddress')
  let start = nl + 1,
    app = '',
    identity = '',
    rejected = 0,
    rows = 0
  const series: number[] = []
  while (start < text.length) {
    const end = text.indexOf('\n', start)
    const row = text.slice(start, end === -1 ? text.length : end).trim()
    start = end === -1 ? text.length : end + 1
    if (!row) continue
    if (++rows > 200000 || row.length > 32768) throw Error('frameSize')
    const x = fields(row)
    if (x.length !== header.length) {
      rejected++
      continue
    }
    const name = (x[appIndex] || '').split(/[\\/]/).pop() || ''
    const key = JSON.stringify([name.toLowerCase(), x[pidIndex], x[chainIndex]])
    if (identity && key !== identity) throw Error('frameMultiple')
    app = name
    identity = key
    const value = x[pos],
      ms = Number(value)
    if (!/^\d+(\.\d+)?$/.test(value) || !(ms > 0 && ms <= 3600000)) {
      rejected++
      continue
    }
    series.push(ms)
  }
  if (series.length < 100) throw Error('insufficientFrames')
  if (rejected > Math.max(2, rows * 0.02)) throw Error('frameFormat')
  return { label, metric: col, app, stats: summarizeFrames(series), rejected }
}
export function comparableFiles(a: FrameFile, b: FrameFile) {
  return a.metric === b.metric && a.app.toLowerCase() === b.app.toLowerCase()
}

// Only include intervals completely contained inside the native worker's
// window. No speculative split based on a delayed UI polling interval.
export function insidePass(
  stamps: number[],
  pass: { startedAt: number; endedAt: number; elapsedMs: number },
) {
  if (!pass.startedAt || Math.abs(pass.endedAt - pass.startedAt - pass.elapsedMs) > 150)
    throw Error('frameInterrupted')
  const left = pass.startedAt + 250,
    right = pass.endedAt - 100
  const points = stamps.filter((ms) => ms >= left && ms <= right)
  if (points.length < 31 || points[0] - left > 250 || right - points[points.length - 1] > 250)
    throw Error('frameInterrupted')
  return summarizeFrames(points.slice(1).map((n, i) => n - points[i]))
}
