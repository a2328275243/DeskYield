import { test as base, expect } from '@playwright/test'
import type { Page } from '@playwright/test'
import { spawn } from 'node:child_process'
import { createInterface } from 'node:readline'
import {
  existsSync,
  mkdtempSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, join, resolve } from 'node:path'

const target = process.env.CARGO_TARGET_DIR || resolve('src-tauri/target')
const exe = join(target, 'debug', 'examples', process.platform === 'win32' ? 'bridge.exe' : 'bridge')
type Lab = { root: string; owned: string; human: string; pass: string; errors: string[] }
const test = base.extend<{ lab: Lab; externalCap: number | null; recoverable: boolean }>({
  externalCap: [null, { option: true }],
  recoverable: [false, { option: true }],
  lab: async ({ page, externalCap, recoverable }, use, testInfo) => {
    const errors: string[] = []
    const temp = realpathSync(tmpdir())
    const root = mkdtempSync(join(temp, 'deskyield-e2e-'))
    const session = '018bcfe5-6800-7000-8000-000000000001'
    const project = join(root, 'Project-A')
    const global = join(root, 'Global-Tools')
    const home = join(root, 'codex-home')
    const records = join(home, 'sessions', '2023', '11', '14')
    for (const path of [project, global, records]) mkdirSync(path, { recursive: true })
    writeFileSync(join(home, 'config.toml'), '# sample budget fixture\n')
    const owned = join(global, 'local-helper.zip')
    const human = join(global, 'personal.txt')
    const pass = join(records, 'rollout-2023-11-14T01-00-00-' + session + '.jsonl')
    writeFileSync(human, 'human')
    const content = 'desk-yield-fixture'.repeat(3600)
    writeFileSync(owned, content)
    const changes: Record<string, unknown> = {
      [owned]: { type: 'add', content },
      [human]: { type: 'update', content: 'human' },
    }
    const module = join(global, 'node_modules', 'project-only')
    mkdirSync(module, { recursive: true })
    for (const name of ['index.js', 'package.json']) {
      const filename = join(module, name),
        text = name === 'index.js' ? 'export const ok=true' : '{"name":"project-only"}'
      writeFileSync(filename, text)
      changes[filename] = { type: 'add', content: text }
    }
    const python = join(global, 'site-packages')
    const wheel = join(python, 'demo-1.0.dist-info')
    mkdirSync(wheel, { recursive: true })
    writeFileSync(join(python, 'unverified-neighbor.py'), 'human')
    const members = [
      ['demo.py', 'flag=1'],
      [
        'demo-1.0.dist-info/RECORD',
        'demo.py,,6\nunverified-neighbor.py,,5\ndemo-1.0.dist-info/RECORD,,\n',
      ],
    ]
    for (const [relative, content] of members) {
      const file = join(python, relative)
      writeFileSync(file, content)
      changes[file] = { type: 'add', content }
    }
    const header = {
      type: 'session_meta',
      payload: { cwd: project, id: session, session_id: session, runtime_workspace_roots: [project] },
    }
    const when = new Date().toISOString()
    writeFileSync(
      pass,
      [
        header,
        {
          type: 'event_msg',
          timestamp: when,
          payload: { type: 'patch_apply_end', success: true, changes },
        },
      ]
        .map((v) => JSON.stringify(v))
        .join('\n'),
    )
    const backend = spawn(exe, [], {
      windowsHide: true,
      stdio: 'pipe',
      env: { ...process.env, CODEX_HOME: home, DY_TEST_SESSION: pass },
    })
    let closing = false
    const callbacks: ((line: string) => void)[] = []
    createInterface({ input: backend.stdout }).on('line', (line) => callbacks.shift()?.(line))
    backend.stderr.on('data', (buf) => errors.push('engine ' + buf.toString().slice(0, 700)))
    backend.on('error', (e) => errors.push('spawn ' + e))
    const closed = new Promise<void>((r) => backend.on('close', () => r()))
    await page.exposeBinding(
      'deskIpc',
      async (_source, cmd: string, payload: { request: Record<string, unknown> }) => {
        if (closing || backend.stdin.writableEnded || backend.exitCode !== null)
          throw new Error('Fixture stopped')
        if (cmd === 'check_version') return { version: '1.0.0-rc.7', newer: false, preview: true }
        if (cmd === 'preview_budget') {
          payload = {
            request: { type: 'fixturePreview', jobs: (payload as unknown as { jobs: number }).jobs },
          }
        } else if (cmd !== 'dispatch') throw new Error('No external effects allowed in UI tests: ' + cmd)
        if (
          ['capture', 'external', 'endSelected', 'guardian', 'enqueue'].includes(
            String(payload.request.type),
          )
        )
          throw new Error('No system capture, external process changes, installs or user commands')
        const line = await new Promise<string>((res) => {
          callbacks.push(res)
          backend.stdin.write(JSON.stringify(payload.request) + '\n')
        })
        const reply = JSON.parse(line)
        if (reply.error) throw new Error(reply.error)
        if (externalCap !== null && Array.isArray(reply.ok?.rows)) {
          reply.ok.rows = [
            {
              pid: 7001,
              parent: null,
              started: 10,
              elapsed: 124,
              agent: 'Sample',
              name: 'sample.exe',
              worker: false,
              cpu: 1,
              memoryMib: 191,
              privateMib: 290,
              ports: ['8080'],
              alerts: [],
              control: {
                birth: '12',
                residentCapMib: null,
                limit: null,
                systemResidentMib: externalCap,
                softRecovery: recoverable ? 1 : undefined,
              },
            },
          ]
          reply.ok.plan.entries = []
          reply.ok.platform.platform = 'windows'
        }
        return reply.ok
      },
    )
    await page.addInitScript(() => {
      const host = window as unknown as { __TAURI_INTERNALS__: unknown; deskIpc: unknown }
      host.__TAURI_INTERNALS__ = { invoke: host.deskIpc }
    })
    page.on('pageerror', (err) => errors.push(String(err)))
    page.on('console', (msg) => {
      if (['error', 'warning'].includes(msg.type()))
        errors.push(msg.type() + ' ' + msg.text().slice(0, 450))
    })
    try {
      await page.goto('/')
      await expect(page).toHaveTitle('DeskYield')
      await expect(page.getByRole('heading', { name: '总览' })).toBeVisible()
      await expect(page.locator('vite-error-overlay')).toHaveCount(0)
      await use({ root, owned, human, pass, errors })
      expect(errors).toEqual([])
    } finally {
      // Stop the UI polling loop before closing its private stdio transport.
      closing = true
      if (!page.isClosed()) await page.close()
      if (backend.stdin.writable) backend.stdin.end()
      await Promise.race([closed, new Promise((r) => setTimeout(r, 2500))])
      if (backend.exitCode === null) backend.kill()
      if (
        dirname(root) === temp &&
        /^deskyield-e2e-[a-zA-Z0-9]{6}$/.test(basename(root)) &&
        realpathSync(root) === root
      ) {
        rmSync(root, { recursive: true, maxRetries: 3 })
      }
      if (errors.length)
        await testInfo.attach('runtime-errors', { body: errors.join('\n'), contentType: 'text/plain' })
    }
  },
})

const nav = (page: Page, label: string) =>
  page.getByRole('navigation').getByRole('button', { name: label, exact: true }).click()
const btn = (page: Page, label: string) => page.getByRole('button', { name: label, exact: true })
const dialogButton = (page: Page, label: string) =>
  page.getByRole('dialog').getByRole('button', { name: label, exact: true })
async function snap(page: Page, name: string) {
  if (process.env.DY_SCREENSHOTS) {
    await page.screenshot({
      path: join(process.env.DY_SCREENSHOTS, name + '.png'),
      animations: 'disabled',
    })
  }
}
test('live telemetry, filtering, rules, plugins and settings', async ({ page, lab }) => {
  expect(lab).toBeDefined()
  await expect(page.locator('.chart-pending')).toHaveCount(0)
  await btn(page, '5 分钟').click()
  await expect(btn(page, '5 分钟')).toHaveAttribute('aria-pressed', 'true')
  await btn(page, '1 分钟').click()
  await page.getByRole('searchbox').fill('definitely-no-matching-executable')
  await expect(page.locator('.empty')).toBeVisible()
  await page.getByRole('searchbox').clear()
  await nav(page, '进程树')
  await expect(page.locator('.tree-summary')).toBeVisible()
  await nav(page, '调度规则')
  await page.getByLabel('CPU 让行线', { exact: true }).fill('45')
  await btn(page, '添加规则').click()
  await page.getByLabel('应用文件名 4').fill('editor.exe')
  await btn(page, '保存更改').click()
  await expect(page.getByText('调度规则已保存')).toBeVisible()
  await snap(page, 'rules')
  await nav(page, '插件')
  await page.getByText(/客户端兼容性/).click()
  await page.getByRole('searchbox', { name: '搜索客户端' }).fill('qWeN')
  await expect(page.locator('.coverage-list tbody tr')).toHaveCount(1)
  await expect(page.locator('.coverage-list')).toContainText('入口实测')
  await expect(page.locator('.coverage-list')).toContainText('可核对工作区')
  await snap(page, 'client-coverage')
  await btn(page, '添加插件').click()
  await dialogButton(page, '安装插件').click()
  await expect(page.locator('.plugin-table')).toContainText('Local Runner')
  await page.getByRole('switch', { name: 'Local Runner' }).click()
  await expect(page.getByRole('switch', { name: 'Local Runner' })).toHaveAttribute(
    'aria-checked',
    'false',
  )
  await nav(page, '设置')
  await expect(page.locator('.updates')).not.toContainText('没有更新版本')
  await btn(page, '检查更新').click()
  await expect(page.locator('.updates')).toContainText('没有更新版本 · 1.0.0-rc.7')
  await page.getByLabel('Language / 语言').selectOption('en')
  await expect(page.getByRole('heading', { name: 'Settings' })).toBeVisible()
  await snap(page, 'english-settings')
  await nav(page, 'Rules')
  await expect(page.getByLabel('CPU trigger', { exact: true })).toHaveValue('45')
  await expect(page.getByLabel('App executable 4')).toHaveValue('editor.exe')
  await nav(page, 'Overview')
  await snap(page, 'english-overview')
})

test.describe('an external memory cap remains visible and protected', () => {
  test.use({ externalCap: 13.875 })
  test('distinguishes working set, private commit and a system cap', async ({ page, lab }) => {
    expect(lab).toBeDefined()
    await expect(page.locator('.main-row .port-link').first()).toHaveText('8080')
    await page.locator('.main-row .text-button').first().click()
    const modal = page.getByRole('dialog')
    await expect(modal.locator('.commit-breakdown')).toContainText('191')
    await expect(modal.locator('.commit-breakdown')).toContainText('290')
    await expect(modal.locator('.system-cap')).toContainText('13.88 MiB')
    await expect(dialogButton(page, '恢复软上限')).toHaveCount(0)
    await expect(modal.getByText('父进程', { exact: true })).toHaveCount(1)
    await expect(modal.getByText('本进程端口', { exact: true })).toHaveCount(1)
    await dialogButton(page, '驻留内存').click()
    await expect(modal.locator('#ws')).toBeDisabled()
    await expect(modal.locator('#ws')).toHaveValue('')
    await expect(dialogButton(page, '应用内存限制')).toBeDisabled()
    await expect(dialogButton(page, '解除内存限制')).toHaveCount(0)
    await expect(modal).toContainText('已有上限低于 64 MiB')
    await snap(page, 'foreign-quota')
    await page.setViewportSize({ width: 780, height: 560 })
    await dialogButton(page, '应用内存限制').scrollIntoViewIfNeeded()
    await expect(dialogButton(page, '应用内存限制')).toBeInViewport()
    await dialogButton(page, '关闭').click()
    await expect(modal).toHaveCount(0)
  })
})

test.describe('previously managed working set', () => {
  test.use({ externalCap: 37.875, recoverable: true })
  test('reviewing an externally modified cap requires a separate decision', async ({ page, lab }) => {
    expect(lab).toBeDefined()
    await page.locator('.main-row .text-button').first().click()
    await dialogButton(page, '驻留内存').click()
    await expect(page.getByRole('dialog')).toContainText('5 分钟')
    await snap(page, 'quota-review')
    await dialogButton(page, '恢复软上限').click()
    await expect(page.getByRole('dialog')).toContainText('37.88 MiB')
    await expect(page.getByRole('dialog')).toContainText('PID 7001')
    await dialogButton(page, '取消').click()
    await expect(page.getByRole('dialog')).toHaveCount(0)
  })
})
test('observe existing processes, review guard and prevent accidental stops', async ({ page, lab }) => {
  expect(lab).toBeDefined()
  await expect(page.getByText('新建任务', { exact: true })).toHaveCount(0)
  await page.keyboard.press('Control+n')
  await expect(page.locator('dialog[open]')).toHaveCount(0)
  await btn(page, '自动模式').click()
  await page.locator('.mode-popup button').filter({ hasText: '游戏模式' }).click()
  await expect(btn(page, '游戏模式')).toBeVisible()
  await nav(page, '进程调度')
  await expect(page.locator('.plan-stats')).toContainText('提交余量')
  await expect(page.locator('.guard-banner')).toContainText('不会暂停或结束进程')
  await page.waitForFunction(
    () => !document.querySelector('.chart-pending') && !document.body.innerText.includes('正在识别进程'),
  )
  await snap(page, 'scheduling')
  await btn(page, '已调整').click()
  await expect(page.locator('.schedule-table tbody tr')).toHaveCount(0)
  await btn(page, '全部').click()
  if (process.platform === 'win32') {
    await btn(page, '开启守护').click()
    await expect(page.getByRole('dialog')).toContainText('不会自动结束进程')
    await dialogButton(page, '取消').click()
  }
  await btn(page, '紧急停止').click()
  await expect(page.getByRole('dialog').getByText(/结束所选/)).toBeDisabled()
  await expect(page.locator('.end-list input:checked')).toHaveCount(0)
  await dialogButton(page, '取消').click()
  await nav(page, '总览')
  const first = page.locator('.main-row .text-button').first()
  if (await first.count()) {
    await first.click()
    await expect(page.getByRole('dialog')).toContainText('PID')
    if (process.platform === 'win32' && (await page.locator('.commit-breakdown').count())) {
      await expect(page.locator('.commit-breakdown')).toContainText('私有提交')
      await expect(page.locator('.commit-breakdown b')).toHaveCount(2)
    }
    const memory = dialogButton(page, '驻留内存')
    if (await memory.count()) {
      await memory.click()
      await expect(page.getByRole('dialog')).toContainText('不会释放已申请的虚拟内存')
      await snap(page, 'memory-limit')
    }
    await dialogButton(page, '关闭').click()
  }
})

test('verified cross-workspace receipt, keep, isolate, restore and explicit purge', async ({
  page,
  lab,
}) => {
  await nav(page, '智能体产物')
  await expect(page.locator('.audit-table')).toContainText('local-helper.zip')
  await expect(page.locator('.audit-table')).not.toContainText('personal.txt')
  await expect(page.locator('.audit-table')).toContainText('Project-A')
  await expect(page.locator('.audit-table')).toContainText('Global-Tools')
  await expect(page.locator('.audit-table')).toContainText('已核实 2/3')
  await expect(page.locator('.audit-table')).not.toContainText('unverified-neighbor.py')
  await snap(page, 'artifacts')
  const distribution = page.locator('.audit-table tbody tr').filter({ hasText: '已核实 2/3' })
  await distribution.getByRole('button', { name: '移入回收区' }).click()
  await expect(page.getByRole('dialog')).toContainText('可能只是软件包的一部分')
  await expect(page.getByRole('dialog')).not.toContainText('unverified-neighbor.py')
  await expect(page.getByRole('dialog').locator('.confirm-list li')).toHaveCount(2)
  await dialogButton(page, '取消').click()
  await page.locator('.artifact-item').filter({ hasText: 'local-helper.zip' }).click()
  await expect(page.getByRole('dialog')).toContainText('018bcfe5-6800-7000-8000-000000000001')
  await expect(page.getByRole('dialog')).toContainText('Project-A')
  await snap(page, 'receipt')
  await dialogButton(page, '关闭').click()
  await page.getByRole('searchbox').fill('018bcfe5 local-helper')
  const row = page.locator('.audit-table tbody tr').filter({ hasText: 'local-helper.zip' })
  await row.getByRole('button', { name: '保留', exact: true }).click()
  await dialogButton(page, '保留').click()
  await expect(row).toHaveCount(0)
  await btn(page, '已保留').click()
  await row.getByRole('button', { name: '移回待处理' }).click()
  await dialogButton(page, '移回待处理').click()
  await btn(page, '待处理').click()
  for (const action of ['移入回收区', '还原', '移入回收区', '永久删除']) {
    await btn(page, action === '移入回收区' ? '待处理' : '回收区').click()
    await row.getByRole('button', { name: action }).click()
    await dialogButton(page, action).click()
    await expect(row).toHaveCount(0)
    expect(existsSync(lab.owned)).toBe(action === '还原')
    expect(readFileSync(lab.human, 'utf8')).toBe('human')
  }
  await page.getByRole('searchbox').clear()
  await btn(page, '待处理').click()
  await page.locator('.artifact-item').filter({ hasText: 'npm · project-only' }).first().click()
  await expect(page.locator('.audit-table tr.subrow')).toHaveCount(2)
})

test('receipt refresh stays pinned during review, then shows newer evidence', async ({ page, lab }) => {
  expect(lab).toBeDefined()
  await nav(page, '智能体产物')
  const row = page.locator('.audit-table tbody tr').filter({ hasText: 'local-helper.zip' })
  const box = row.getByRole('checkbox')
  await box.check()
  // Change one unrelated fixture receipt through the real in-memory store,
  // simulating an event arriving between user selection and confirmation.
  await page.evaluate(async () => {
    const host = window as unknown as { deskIpc: (command: string, payload: unknown) => Promise<any> }
    const state = await host.deskIpc('dispatch', { request: { type: 'artifacts' } })
    const ids = state.items
      .filter((p: { title: string }) => p.title.startsWith('npm · project-only'))
      .map((p: { id: number }) => p.id)
    if (ids.length !== 2) throw Error('missing package fixtures')
    await host.deskIpc('dispatch', { request: { type: 'decide', ids, action: 'keep' } })
  })
  await expect(page.getByText('有新的产物记录')).toBeVisible()
  await expect(box).toBeChecked()
  await expect(page.locator('.audit-table')).toContainText('npm · project-only')
  await box.uncheck()
  await expect(page.locator('.audit-table')).not.toContainText('npm · project-only', { timeout: 8500 })
  await expect(row).toBeVisible()
  expect(readFileSync(lab.human, 'utf8')).toBe('human')
})

test('occupied restore target remains visible in recovery without overwriting', async ({
  page,
  lab,
}) => {
  await nav(page, '智能体产物')
  const row = page.locator('.audit-table tbody tr').filter({ hasText: 'local-helper.zip' })
  await row.getByRole('button', { name: '移入回收区' }).click()
  await dialogButton(page, '移入回收区').click()
  await expect(row).toHaveCount(0)
  writeFileSync(lab.owned, 'a newer copy', { flag: 'wx' })
  await btn(page, '异常与恢复').click()
  const review = page.getByRole('dialog')
  await expect(review).toContainText('原位置已被占用')
  await expect(review).toContainText('local-helper.zip')
  await expect(review).toContainText('.deskyield-hold-')
  await expect(review.getByRole('button', { name: '永久删除' })).toHaveCount(0)
  await dialogButton(page, '完成').click()
  expect(readFileSync(lab.owned, 'utf8')).toBe('a newer copy')
})

test('project statement links to its verified receipts and does not count neighbors', async ({
  page,
  lab,
}) => {
  await nav(page, '智能体产物')
  await btn(page, '项目账单').click()
  const bills = page.locator('.bill-table')
  await expect(bills).toContainText('Project-A')
  await expect(bills).not.toContainText('personal.txt')
  await page.locator('.bill-title').first().click()
  await expect(page.locator('.bill-breakdown')).toContainText('工作区外 5')
  await expect(page.locator('.bill-breakdown')).toContainText('文件 5')
  await snap(page, 'projects')
  await btn(page, '查看明细').click()
  await expect(page.locator('.project-context')).toContainText('Project-A')
  await expect(page.locator('.audit-table')).toContainText('local-helper.zip')
  await expect(page.locator('.audit-table')).not.toContainText('personal.txt')
  await btn(page, '查看全部项目').click()
  await expect(page.locator('.project-context')).toHaveCount(0)
  expect(readFileSync(lab.human, 'utf8')).toBe('human')
})

test('build settings are preview-only until native confirmation', async ({ page, lab }) => {
  await nav(page, '调度规则')
  await page.getByText('从源头减少构建并发').click()
  await btn(page, '预览配置').click()
  await expect(page.locator('.budget-preview pre')).toContainText('CARGO_BUILD_JOBS = "2"')
  await page.getByLabel('并发数', { exact: true }).fill('1')
  await expect(page.locator('.budget-preview')).toHaveCount(0)
  await btn(page, '预览配置').click()
  await expect(page.locator('.budget-preview pre')).toContainText('RAYON_NUM_THREADS = "1"')
  expect(readFileSync(join(lab.root, 'codex-home', 'config.toml'), 'utf8')).toBe(
    '# sample budget fixture\n',
  )
  await snap(page, 'client-budget')
})
test('local frame CSV comparison blocks mixed captures and clears stale results', async ({
  page,
  lab,
}) => {
  expect(lab).toBeDefined()
  await nav(page, '性能对比')
  await page.locator('.frame-files summary').click()
  const csv = (app: string, v: number) => ({
    name: app + '.csv',
    mimeType: 'text/csv',
    buffer: Buffer.from(
      'Application,ProcessID,MsBetweenPresents\n' +
        Array(150)
          .fill(app + ',5,' + v)
          .join('\n'),
    ),
  })
  const off = page.getByLabel('关闭调度 · CSV', { exact: true }),
    on = page.getByLabel('开启调度 · CSV', { exact: true })
  await off.setInputFiles(csv('Road.exe', 20))
  await on.setInputFiles(csv('Other.exe', 10))
  await expect(page.locator('.frame-files')).toContainText('无法直接比较')
  await expect(page.locator('.frame-comparison')).toHaveCount(0)
  await on.setInputFiles(csv('Road.exe', 10))
  await expect(page.locator('.frame-comparison')).toContainText('100.0 FPS')
  await expect(page.locator('.frame-comparison')).toContainText('+100.0%')
  await page.locator('.frame-files').scrollIntoViewIfNeeded()
  await snap(page, 'csv')
  await page.setViewportSize({ width: 800, height: 590 })
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
  await btn(page, '清除 开启调度 · CSV').click()
  await expect(page.locator('.frame-comparison')).toHaveCount(0)
  await on.setInputFiles(csv('Road.exe', 10))
  await expect(page.locator('.frame-comparison')).toBeVisible()
  await nav(page, '总览')
  await nav(page, '性能对比')
  await expect(page.locator('.frame-files')).not.toContainText('Road.exe')
})
test('real completed CPU benchmark with opt-in foreground rendering', async ({ page, lab }) => {
  expect(lab).toBeDefined()
  await nav(page, '性能对比')
  const render = page.getByLabel('同时测试前台渲染')
  await expect(render).not.toBeChecked()
  await render.check()
  await btn(page, '开始测试').click()
  await expect(page.getByText(/第一轮/)).toBeVisible()
  await expect(page.locator('.render-trial canvas')).toBeVisible()
  await snap(page, 'scene')
  await expect(page.locator('.bench-table')).toBeVisible({ timeout: 35000 })
  await expect(page.locator('.bench-table')).toContainText('M/s')
  await expect(page.locator('.frame-comparison')).toContainText('1% low')
  expect(
    parseFloat(await page.locator('.frame-comparison tbody tr:first-child td:nth-child(2)').innerText()),
  ).toBeGreaterThan(0)
  await expect(page.locator('.render-trial canvas')).toHaveCount(0)
  await snap(page, 'benchmark')
})

test('layout and real sampling on large, laptop and phone viewports', async ({ page, lab }) => {
  expect(lab).toBeDefined()
  await expect(page.locator('.chart-pending')).toHaveCount(0)
  await page.waitForFunction(
    () => {
      const v = document.querySelector('.chart-inner polyline')
      return !!v && (v.getAttribute('points') || '').split(' ').length >= 5
    },
    null,
    { timeout: 30000 },
  )
  for (const [width, height] of [
    [1536, 1024],
    [1240, 828],
    [880, 690],
    [390, 844],
  ]) {
    await page.setViewportSize({ width, height })
    await expect(page.locator('.telemetry')).toBeVisible()
    const size = await page.evaluate(() => ({
      width: document.documentElement.scrollWidth,
      client: document.documentElement.clientWidth,
      mainWidth: document.querySelector('main')!.scrollWidth,
      mainClient: document.querySelector('main')!.clientWidth,
    }))
    expect(size.width).toBe(size.client)
    expect(size.mainWidth).toBeLessThanOrEqual(size.mainClient + 1)
    await snap(page, 'overview-' + width)
  }
  await btn(page, '打开导航').click()
  await nav(page, '智能体产物')
  await expect(page.locator('.audit-table')).toContainText('local-helper.zip')
  await snap(page, 'mobile-artifacts')
})
