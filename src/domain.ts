import type { Mode, Proc, T, Settings, Directive } from './types.ts'

export function modeName(mode: Mode, t: T) {
  return {
    auto: t('自动模式', 'Automatic'),
    work: t('工作模式', 'Work'),
    game: t('游戏模式', 'Gaming'),
    idle: t('空闲全速', 'Full speed'),
  }[mode]
}
export function stateName(state: Directive['state'], t: T) {
  return {
    protected: t('已保护', 'Protected'),
    normal: t('正常', 'Normal'),
    watch: t('监控中', 'Observed'),
    yield: t('已让行', 'Yielding'),
    manual: t('手动限制', 'Manual'),
    cooldown: t('已放宽', 'Relaxed'),
    denied: t('未生效', 'Unapplied'),
  }[state]
}
export function explainReason(reason: string, t: T) {
  const dict: Record<string, string> = {
    forecast: t('预计即将触及预留线', 'Low headroom predicted'),
    physical: t('可用内存偏低', 'Low physical memory'),
    commit: t('系统提交余量偏低', 'Low commit headroom'),
    budget: t('工作集合计超过预算', 'Agent memory threshold'),
    normal: t('余量充足', 'Healthy headroom'),
    recovering: t('正在确认压力回落', 'Checking recovery'),
    disabled: t('仅观察', 'Observe only'),
    platform: t('此平台仅观察', 'Monitor only on this platform'),
    slot: t('正常运行', 'Normal priority'),
    slots: t('超出优先席位', 'Beyond priority slots'),
    game: t('游戏模式让行', 'Gaming priority'),
    cpu: t('工作进程 CPU 偏高', 'High worker CPU'),
    conversation: t('不自动调整', 'No automatic changes'),
    foreground: t('前台应用', 'Foreground application'),
    user: t('用户设置', 'Manual setting'),
    unverified: t('未核实进程身份', 'Unverified identity'),
    permissions: t('系统拒绝调整', 'Permission unavailable'),
    noProgress: t('进度不可见，已放宽', 'No progress observed, relaxed'),
    faults: t('缺页激增，已放宽', 'High page faults, relaxed'),
    lostCounters: t('计数器不可用，已放宽', 'Counters unavailable, relaxed'),
  }
  return dict[reason] ?? reason
}
export function describe(raw: string | null | undefined, t: T) {
  if (!raw) return ''
  const [code, ...details] = raw.split('|')
  const dict: Record<string, string> = {
    externalDenied: t(
      '仅允许控制当前用户会话中可核实的普通智能体进程。受保护的目标已被拒绝。',
      'Only verified processes in this user session are eligible. Protected target refused.',
    ),
    externalStale: t(
      '进程已退出或身份发生变化，请刷新进程列表。',
      'The process ended or its identity changed. Refresh the list.',
    ),
    externalFailure: t(
      'Windows 拒绝此操作。目标可能受保护或已有冲突的作业限制。',
      'Windows rejected the operation. The process may be protected or have incompatible job limits.',
    ),
    externalUnverified: t(
      '系统未确认新上限，已尝试撤销。',
      'Could not verify the new CPU limit. Rollback requested.',
    ),
    externalWaiting: t(
      '已请求结束进程，正在等待系统确认。',
      'Termination requested. Waiting for confirmation.',
    ),
    invalidSelection: t('请选择 1 至 1000 个不同的项目', 'Select 1 to 1,000 distinct items'),
    missingArtifact: t('记录已失效，请刷新清单', 'Receipt expired. Refresh the list.'),
    fileInUse: t('文件正在使用或不可访问', 'File in use or inaccessible'),
    changedArtifact: t(
      '内容或文件身份已变化，已取消操作',
      'Identity or content changed. Operation cancelled.',
    ),
    unsafePath: t('无法验证该文件，操作已取消', 'File could not be verified. Operation cancelled.'),
    protected: t('此项受保护，不能直接清理', 'This item is protected from cleanup.'),
    destinationExists: t(
      '目标位置已有文件或注册表键，无法覆盖',
      'A file or key exists at the destination. No overwrite allowed.',
    ),
    keyAccess: t('无法访问此注册表键', 'Cannot access this registry key'),
    capture: t('无法启动采集器', 'Could not start capture'),
    alreadyRecording: t('采集正在运行', 'Capture already running'),
    captureBacklog: t(
      '事件量过大，部分记录未接收',
      'Capture backlog full. Some events were not received.',
    ),
    unsupported: t('当前系统不支持此功能', 'Unavailable on this platform'),
    invalidSession: t('记录格式或会话身份不匹配', 'Invalid format or mismatched session identity'),
    sessionLarge: t('请选择小于 128 MiB 的会话文件', 'Choose a session below 128 MiB'),
    sessionLocation: t(
      '只接受 Codex 或 Claude Code 原生会话目录中的 JSONL 文件',
      'Choose a JSONL from the native Codex or Claude Code sessions directory.',
    ),
    cpu: t('CPU 持续偏高', 'Sustained high CPU'),
    memory: t('内存超过阈值', 'High memory'),
    detached: t('原父进程已退出，建议检查', 'Parent exited, review this process'),
    badResidentCap: t('驻留上限需至少 64 MiB', 'Resident cap must be at least 64 MiB'),
    existingCap: t('已有工作集限制与本次设置冲突', 'Conflicting working-set limits'),
    limitReadback: t('Windows 没有确认该限制，未计作成功', 'Windows did not verify this change'),
    externalOverride: t(
      '其他程序调整了限额，已放弃覆盖',
      'Another program changed the limit. Left untouched.',
    ),
    partialStop: t('未结束的进程数', 'Processes that could not be stopped'),
    invalidBudget: t('请检查 CPU、内存和并发数的范围', 'Check CPU, memory and concurrency limits'),
    invalidRule: t(
      '应用名为空、重复或含有路径。请只填写文件名。',
      'Enter unique executable names without paths.',
    ),
    invalidPlugin: t(
      '识别插件格式无效。请检查版本、ID 和进程名。',
      'Invalid manifest. Check its version, ID and process names.',
    ),
    duplicatePlugin: t('插件 ID 或进程名已经存在', 'A plugin already uses this ID or executable'),
    invalidSettings: t('请检查数值范围和规则数量', 'Check preferences and rule counts'),
    busy: t('性能测试正在运行', 'Benchmark running'),
    launch: t('无法启动内置测试', 'Failed to start the built-in benchmark'),
    timeout: t('测试超时，已结束', 'Benchmark timed out'),
    probeFailure: t('测试进程未返回有效数据', 'Benchmark returned no valid data'),
    lowMemory: t('可用内存低于系统预留量加 256 MiB', 'Less than 256 MiB free above the reserve'),
    storage: t('本地记录读写失败', 'Local storage error'),
    invalidStorage: t('本地记录格式异常', 'Invalid local settings'),
    jsonOnly: t('请保存为 .json 文件', 'Choose a .json file name'),
    internal: t('本地服务异常，请重新启动应用', 'Local engine unavailable. Restart DeskYield.'),
    windowsJob: t('Windows 作业对象', 'Windows Job Object'),
    cgroup: 'Linux cgroup v2',
    processGroup: t('进程组 · 采样内存限制', 'Process group · sampled memory limit'),
  }
  return [dict[code] ?? code, ...details].join(' · ')
}
export const pct = (n: number) => n.toFixed(1) + '%'
export const size = (mib: number) =>
  mib >= 1024
    ? (mib / 1024).toFixed(2) + ' GiB'
    : mib >= 10
      ? Math.round(mib) + ' MiB'
      : mib.toFixed(1) + ' MiB'
export const pair = (mib: number, total: number) =>
  (mib / 1024).toFixed(1) + ' / ' + (total / 1024).toFixed(1).replace(/\.0$/, '') + ' GiB'
export const pad = (n: number) => String(n).padStart(2, '0')
export function clock(at: number) {
  const d = new Date(at)
  return pad(d.getHours()) + ':' + pad(d.getMinutes()) + ':' + pad(d.getSeconds())
}
export function elapsed(sec: number) {
  const s = Math.max(0, Math.floor(sec))
  return pad(Math.floor(s / 3600)) + ':' + pad(Math.floor(s / 60) % 60) + ':' + pad(s % 60)
}
export const rowKey = (p: Proc) => p.pid + '-' + (p.control?.birth ?? p.started)
export interface TreeNode {
  row: Proc
  key: string
  children: TreeNode[]
  name: string
  cpu: number
  memory: number
  ports: string[]
  count: number
  alerts: string[]
  search: string
}
export function forest(rows: Proc[]) {
  const labels = new Map(rows.map((p) => [p.pid, p.agent]))
  const map = new Map<number, TreeNode>()
  const roots: TreeNode[] = []
  for (const row of rows) {
    const name =
      row.agent && (row.parent === null || row.agent !== labels.get(row.parent)) ? row.agent : row.name
    const node: TreeNode = {
      row,
      key: rowKey(row),
      children: [],
      name,
      cpu: row.cpu,
      memory: row.memoryMib,
      ports: [...row.ports],
      count: 1,
      alerts: [...row.alerts],
      search: [name, row.name, row.agent, row.pid, ...row.ports].join(' ').toLowerCase(),
    }
    map.set(row.pid, node)
  }
  for (const node of map.values()) {
    const parent = node.row.parent !== null ? map.get(node.row.parent) : undefined
    if (parent && parent !== node) parent.children.push(node)
    else roots.push(node)
  }
  // Use an iterative postorder walk so a deep user-launched process chain cannot exhaust the webview stack.
  const ordered = [...roots]
  for (let i = 0; i < ordered.length; i++) for (const c of ordered[i].children) ordered.push(c)
  for (let i = ordered.length - 1; i >= 0; i--) {
    const item = ordered[i]
    if (item.children.length) {
      const ports = new Set(item.ports),
        alerts = new Set(item.alerts)
      for (const child of item.children) {
        item.cpu += child.cpu
        item.memory += child.memory
        item.count += child.count
        child.ports.forEach((p) => ports.add(p))
        child.alerts.forEach((a) => alerts.add(a))
      }
      item.ports = Array.from(ports)
      item.alerts = Array.from(alerts)
    }
    item.cpu = Math.min(item.cpu, 100)
  }
  roots.sort((a, b) => a.row.started - b.row.started || a.row.pid - b.row.pid)
  return { roots, map }
}
export type Filter = 'all' | 'workers' | 'observed' | 'alerts'
export interface FlatRow {
  node: TreeNode
  level: number
  open: boolean
  branch: boolean
}
export function visible(
  roots: TreeNode[],
  filter: Filter,
  query: string,
  expanded: Set<string>,
  deep: boolean,
) {
  const out: FlatRow[] = []
  const q = query.toLowerCase().trim()
  const nodes = roots.slice()
  for (let i = 0; i < nodes.length; i++) for (const c of nodes[i].children) nodes.push(c)
  const matches = new Set<TreeNode>()
  for (let i = nodes.length - 1; i >= 0; i--) {
    const n = nodes[i]
    const ok =
      filter === 'all' ||
      (filter === 'workers' && n.row.worker) ||
      (filter === 'observed' && !n.row.control) ||
      (filter === 'alerts' && n.row.alerts.length)
    if ((ok && n.search.includes(q)) || n.children.some((c) => matches.has(c))) matches.add(n)
  }
  const stack = roots.map((node) => ({ node, level: 0 })).reverse()
  while (stack.length) {
    const { node, level } = stack.pop()!
    if (!matches.has(node)) continue
    const branch = node.children.some((c) => matches.has(c))
    const open =
      branch &&
      (q !== '' || filter === 'alerts' || (deep ? !expanded.has(node.key) : expanded.has(node.key)))
    out.push({ node, level, branch, open })
    if (open)
      for (let i = node.children.length - 1; i >= 0; i--)
        stack.push({ node: node.children[i], level: level + 1 })
  }
  return out
}
export function appRulesValid(settings: Settings) {
  const apps = new Set<string>()
  for (const { app } of settings.rules) {
    const key = app
      .trim()
      .toLowerCase()
      .replace(/\.exe$/, '')
    if (!key || apps.has(key) || /[\\/?*<>|":]/.test(app)) return false
    apps.add(key)
  }
  return true
}
