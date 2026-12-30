import { test } from 'node:test'
import assert from 'node:assert/strict'
import { elapsed, forest, visible } from '../src/domain.ts'
import type { Proc, Artifact } from '../src/types.ts'
import { matches, footprint, groups } from '../src/artifactData.ts'

const processRow = (pid: number, parent: number | null): Proc => ({
  pid,
  parent,
  name: 'app-' + pid,
  agent: !parent ? 'Codex' : null,
  worker: false,
  started: 1,
  elapsed: 5,
  cpu: 5,
  memoryMib: 160,
  ports: pid === 1 ? [] : ['TCP 5173'],
  alerts: [],
})
test('tree rolls up each pid once and keeps search ancestors', () => {
  const { roots } = forest([processRow(1, null), processRow(2, 1), processRow(3, 2)])
  assert.equal(roots[0].cpu, 15)
  assert.equal(roots[0].memory, 480)
  assert.deepEqual(roots[0].ports, ['TCP 5173'])
  assert.equal(visible(roots, 'all', '', new Set(), false).length, 1)
  assert.deepEqual(
    visible(roots, 'all', 'app-3', new Set(), false).map((v) => v.node.row.pid),
    [1, 2, 3],
  )
  assert.equal(visible(roots, 'workers', '', new Set(), false).length, 0)
  assert.equal(elapsed(90305), '25:05:05')
})
test('different sessions with a shared global destination stay separate', () => {
  const entry = {
    id: 1,
    kind: 'package',
    agent: 'Codex',
    title: 'npm · demo',
    project: '/a',
    path: '/global/node_modules/demo/index.js',
    state: 'new',
    context: { sessionId: 'session-100', workspaceRoots: ['/a'] },
    length: 30,
    allocation: 4096,
    registry: false,
  } as Artifact
  const other = { ...entry, id: 2, context: { ...entry.context, sessionId: 'session-200' } }
  assert.equal(groups([entry, other]).length, 2)
  assert(matches(entry, 'session-100', '/a', 'package', 'Codex'))
  assert(!matches(entry, 'session-200', '/a', '', ''))
  assert(!matches(entry, '', '/global', '', ''))
  const totals = footprint([entry, { ...other, registry: true, length: 8, allocation: 0 }])
  assert.deepEqual(totals, { logical: 30, allocated: 4096, files: 1, keys: 1, registry: 8 })
})
test('a package name alone cannot merge two installation targets', () => {
  const a = {
    id: 1,
    kind: 'package',
    title: 'npm · demo',
    agent: 'Qwen Code',
    context: { sessionId: 'one' },
    path: '/first/node_modules/demo/index.js',
  } as Artifact
  assert.equal(groups([a, { ...a, id: 2, path: '/second/node_modules/demo/index.js' }]).length, 2)
  assert.equal(groups([a, { ...a, id: 3, path: '/first/node_modules/demo/cli/start.js' }]).length, 1)
})
test('only the verified subset of one installation is grouped and counted', () => {
  const item = {
    id: 10,
    kind: 'package',
    agent: 'Codex',
    title: 'Python · demo-1.0',
    manifest: { id: 10, members: 7 },
    path: '/global/site-packages/demo-1.0.dist-info/RECORD',
    context: { sessionId: 'a' },
    allocation: 512,
    length: 500,
  } as Artifact
  const module = { ...item, id: 11, path: '/global/site-packages/demo.py', allocation: 1024 }
  const group = groups([item, module])
  assert.equal(group.length, 1)
  assert.equal(group[0].items.length, 2)
  assert.equal(group[0].entry.manifest?.members, 7)
  assert.equal(footprint(group[0].items).allocated, 1536)
  assert.equal(groups([item, { ...module, manifest: { id: 12, members: 7 } }]).length, 2)
  assert.equal(groups([item, { ...module, context: { ...module.context, sessionId: 'b' } }]).length, 2)
})
