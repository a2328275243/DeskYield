import { test } from 'node:test'
import assert from 'node:assert/strict'
import { type Entry, type Bills, accumulate, orderBills } from '../src/billing.ts'
const r: Entry = {
  project: '/workspace-a',
  agent: 'Codex',
  session: 's-a',
  disk: 8192,
  bytes: 4444,
  at: 1,
  lastUsed: null,
  kind: 'file',
  registry: false,
  state: 'new',
  blocked: false,
  outside: true,
  shared: false,
  unresolved: false,
}
test('project totals include held files only once and separate registry values and protected files', () => {
  const bills: Bills = new Map()
  accumulate(bills, [
    r,
    { ...r, disk: 1024, state: 'held' },
    { ...r, disk: 4096, blocked: true, shared: true },
  ])
  accumulate(bills, [
    {
      ...r,
      agent: 'DeepSeek Harness',
      kind: 'registry',
      registry: true,
      bytes: 14,
      disk: 0,
      unresolved: true,
      blocked: true,
    },
    { ...r, project: null, session: null, bytes: 1, disk: 512 },
  ])
  const rows = orderBills(bills)
  assert.equal(rows.length, 2)
  assert.equal(rows[0].disk, 13312)
  assert.equal(rows[0].keys, 1)
  assert.equal(rows[0].values, 14)
  assert.equal(rows[0].agents.size, 2)
  assert.equal(rows[0].sessions.size, 2)
  assert.equal(rows[0].files, 3)
  assert.equal(rows[0].outside, 3)
  assert.equal(rows[0].held, 1024)
  assert.equal(rows[0].shared, 4096)
  assert.equal(rows[0].eligible, 8192)
  assert.equal(rows[1].project, null)
})
test('across page boundaries one project stays one project, different paths never merge', () => {
  const bills: Bills = new Map()
  for (let n = 0; n < 4; n++)
    accumulate(
      bills,
      Array.from({ length: 128 }, () => r),
    )
  accumulate(bills, [{ ...r, project: '/other/workspace-a' }])
  assert.equal(bills.size, 2)
  assert.equal(bills.get('/workspace-a')?.files, 512)
  assert.equal(bills.get('/workspace-a')?.sessions.size, 1)
})
