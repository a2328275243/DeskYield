import type { Page, Reading, Request, Snapshot } from './types.ts'

type WindowData = Pick<Snapshot, 'history' | 'historyAnchor' | 'historyEpoch' | 'historyStart'>

export function pollRequest(previous: WindowData | null): Request {
  const last = previous?.history.at(-1)
  if (!last || !previous || !Number.isSafeInteger(previous.historyEpoch)) return { type: 'snapshot' }
  return { type: 'poll', after: last.at, epoch: previous.historyEpoch }
}

export function mergeHistory(previous: WindowData | null, current: WindowData): Reading[] | null {
  if (current.historyAnchor == null) return current.history
  if (
    !previous ||
    previous.historyEpoch !== current.historyEpoch ||
    previous.history.at(-1)?.at !== current.historyAnchor ||
    current.historyStart == null
  )
    return null
  const from = previous.history.findIndex((v) => v.at === current.historyStart)
  if (from < 0) return null
  const kept = from === 0 ? previous.history : previous.history.slice(from)
  let at = current.historyAnchor
  for (const point of current.history) {
    if (point.at <= at) return null
    at = point.at
  }
  return current.history.length ? kept.concat(current.history) : kept
}

export function canReleaseView(page: Page, dialogOpen: boolean, searchActive: boolean) {
  return !dialogOpen && !searchActive && (page === 'overview' || page === 'tree' || page === 'schedule')
}
