import { test } from 'node:test'
import assert from 'node:assert/strict'
import { summarizeFrames, parseFrames, comparableFiles, insidePass } from '../src/frameData.ts'
test('slow frames are retained and 1% low uses frame times, not mean FPS', () => {
  const sample = summarizeFrames([...Array(99).fill(10), 100])
  assert.equal(sample.low, 10)
  assert.equal(sample.frames, 100)
  assert.equal(sample.p95, 10)
  assert.equal(sample.over33, 1)
  assert(Math.abs(sample.fps - 100000 / 1090) < 0.001)
})
test('native pass windows exclude the gap and reject clock drift or hidden frames', () => {
  const stamps = [
    ...Array.from({ length: 401 }, (_, i) => 1000 + i * 10),
    ...Array.from({ length: 201 }, (_, i) => 6000 + i * 20),
  ]
  const first = { startedAt: 1000, endedAt: 5000, elapsedMs: 4000 }
  assert.equal(insidePass(stamps, first).fps, 100)
  assert.equal(insidePass(stamps, { ...first, startedAt: 6000, endedAt: 10000 }).fps, 50)
  assert.throws(() => insidePass(stamps, { ...first, endedAt: 5500 }), /frameInterrupted/)
  assert.throws(() => insidePass(stamps.slice(140), first), /frameInterrupted/)
})
test('reads quoted game names and rejects mixed frame streams and incompatible comparisons', () => {
  const file = (app: string, field = 'MsBetweenPresents') =>
    '\ufeffApplication,ProcessID,' +
    field +
    '\r\n' +
    Array(101)
      .fill('"' + app + '",7,16.667')
      .join('\r\n')
  const a = parseFrames(file('Example, demo.exe'), 'a')
  assert.equal(a.stats.frames, 101)
  assert.equal(a.app, 'Example, demo.exe')
  assert(!comparableFiles(a, parseFrames(file('Other.exe'), 'b')))
  assert(!comparableFiles(a, parseFrames(file('Example, demo.exe', 'FrameTime'), 'b')))
  assert.throws(() => parseFrames(file('Game.exe') + '\nGame.exe,8,19', 'a'), /frameMultiple/)
  assert.throws(() => parseFrames('frameTime\n0\n-1', 'b'), /insufficientFrames/)
  assert.throws(() => parseFrames(file('x', 'percent'), 'c'), /frameFormat/)
})
