import { test } from 'node:test'
import assert from 'node:assert/strict'
import type { Reading } from '../src/types.ts'
import { canReleaseView, mergeHistory, pollRequest } from '../src/telemetryData.ts'

const sample = (at: number) => ({ at }) as Reading
const old = {
  history: [sample(2), sample(4), sample(6)],
  historyEpoch: 17,
  historyAnchor: null,
  historyStart: 2,
}
test('history deltas trim old samples and preserve the array on idle ticks', () => {
  assert.deepEqual(pollRequest(null), { type: 'snapshot' })
  assert.deepEqual(pollRequest(old), { type: 'poll', after: 6, epoch: 17 })
  const batch = { ...old, history: [], historyAnchor: 6 }
  assert.equal(mergeHistory(old, batch), old.history)
  assert.deepEqual(
    mergeHistory(old, { ...batch, historyStart: 4, history: [sample(8), sample(10)] }),
    [4, 6, 8, 10].map(sample),
  )
})
test('a stale or inconsistent history anchor cannot splice two timelines', () => {
  const base = { ...old, historyAnchor: 6, history: [sample(8)] }
  for (const patch of [
    { historyEpoch: 18 },
    { historyAnchor: 4 },
    { historyStart: 3 },
    { history: [sample(6)] },
    { history: [sample(9), sample(7)] },
  ]) {
    assert.equal(mergeHistory(old, { ...base, ...patch }), null)
  }
  assert.deepEqual(
    mergeHistory(old, {
      ...base,
      historyEpoch: 18,
      historyAnchor: null,
      historyStart: null,
      history: [],
    }),
    [],
  )
})
test('only unoccupied monitoring pages can release the view', () => {
  for (const page of ['overview', 'tree', 'schedule'] as const) {
    assert.equal(canReleaseView(page, false, false), true)
    assert.equal(canReleaseView(page, true, false), false)
    assert.equal(canReleaseView(page, false, true), false)
  }
  for (const page of ['settings', 'rules', 'plugins', 'artifacts', 'bench'] as const) {
    assert.equal(canReleaseView(page, false, false), false)
  }
})
