import { useMemo, useState } from 'react'
import {
  MemoryStick,
  Layers,
  Box,
  TrendingUp,
  ShieldCheck,
  ShieldAlert,
  ChevronDown,
  Activity,
  Search,
  LifeBuoy,
  RotateCcw,
  Shield,
} from 'lucide-react'
import { AgentIcon, Modal, Status, Empty, Message } from './ui'
import type { PageProps, ConfirmAction, T, Directive, Proc } from './types'
import { size, forest, explainReason, describe, stateName, modeName, rowKey } from './domain'
import { ProcessSheet } from './Processes'

type Confirm = (a: ConfirmAction) => void
function owner(p: Proc, map: Map<number, Proc>) {
  let next: Proc | undefined = p
  for (let i = 0; next && i < 36; i++) {
    if (next.agent) return next.agent
    next = next.parent ? map.get(next.parent) : undefined
  }
  return '—'
}
function tone(v: Directive) {
  if (v.state === 'denied') return 'danger'
  if (v.state === 'protected' || v.state === 'manual') return 'blue'
  if (v.state === 'watch') return 'neutral'
  if (v.state === 'normal') return 'ok'
  return 'warn'
}
function measures(p: Proc, d: Directive, t: T) {
  const out: string[] = []
  if (p.control?.limit) out.push('CPU ' + p.control.limit + '%')
  if (d.residentMib) out.push(t('驻留 ', 'RAM ') + size(d.residentMib))
  if (!d.residentMib && p.control?.systemResidentMib && p.control.systemResidentMib > 0) {
    out.push(t('外部驻留上限 ', 'External RAM cap ') + p.control.systemResidentMib.toFixed(2) + ' MiB')
  }
  if (d.priority) out.push(t('低 CPU 优先级', 'Lower CPU priority'))
  if (d.memoryPriority) out.push(t('后台内存优先级', 'Lower memory priority'))
  if (d.cooldownSecs > 0) out.push(explainReason(d.reason, t) + ' · ' + d.cooldownSecs + 's')
  if (d.waitedSecs > 0 && !d.preferred && d.state === 'yield')
    out.push(t('已让行 ', 'Yielded ') + d.waitedSecs + 's')
  return out.length ? out.join(' · ') : explainReason(d.reason, t)
}
function restore(t: T, confirm: Confirm) {
  confirm({
    title: t('解除全部限制', 'Release all limits'),
    body: t(
      '关闭守护，撤销 DeskYield 设置的 CPU 和工作集限制，保留各个智能体继续运行。',
      'Turn off guard and release DeskYield CPU and memory settings. Agents stay running.',
    ),
    button: t('解除限制', 'Release limits'),
    request: { type: 'releaseAll' },
  })
}

export function Scheduling({ data, t, confirm }: PageProps & { confirm: Confirm }) {
  const [view, setView] = useState('all')
  const [show, setShow] = useState(50)
  const [picked, pick] = useState<string | null>(null)
  const { plan, reading: r, settings } = data
  const f = plan.forecast
  const tree = useMemo(() => forest(data.rows), [data.rows])
  const rows = new Map(data.rows.map((v) => [v.pid, v]))
  const active = plan.entries.filter(
    (d) => d.priority || d.memoryPriority || d.residentMib != null || d.state === 'manual',
  )
  const ordered = plan.entries
    .filter(
      (d) =>
        view === 'all' ||
        (view === 'yield'
          ? ['yield', 'manual', 'cooldown', 'denied'].includes(d.state)
          : d.state === 'protected'),
    )
    .sort((a, b) => {
      const score = (d: Directive) =>
        d.state === 'denied'
          ? 6
          : d.state === 'cooldown'
            ? 5
            : d.state === 'yield' || d.state === 'manual'
              ? 4
              : rows.get(d.pid)?.worker
                ? 3
                : rows.get(d.pid)?.agent
                  ? 2
                  : 1
      return (
        score(b) - score(a) || Number(rows.get(b.pid)?.memoryMib) - Number(rows.get(a.pid)?.memoryMib)
      )
    })
  const budget = settings[data.effective]
  const roles: Record<string, string> = {
    agent: t('对话主机', 'Agent'),
    mcp: 'MCP',
    terminal: t('终端', 'Terminal'),
    indexer: t('索引', 'Indexer'),
    inference: t('本地推理', 'Inference'),
    test: t('测试', 'Tests'),
    tool: t('计算工具', 'Tool'),
    compiler: t('构建', 'Build'),
    service: t('服务', 'Service'),
    other: t('辅助进程', 'Helper'),
  }
  const trend =
    f.stability === 'steady'
      ? t('稳定', 'Steady')
      : f.stability === 'noisy'
        ? t('波动较大', 'Variable')
        : f.stability === 'short'
          ? t('样本较少', 'Short window')
          : t('采样中', 'Collecting')
  const levels = {
    normal: t('内存充足', 'Healthy headroom'),
    approaching: t('接近预留线', 'Approaching reserve'),
    tight: t('内存紧张', 'Low memory'),
    critical: t('内存压力高', 'High pressure'),
  }
  const metrics = [
    {
      icon: MemoryStick,
      tone: 'green',
      label: t('可用内存', 'Available RAM'),
      value: size(r.availableMib),
    },
    {
      icon: Layers,
      tone: 'violet',
      label: t('提交余量', 'Commit headroom'),
      value: r.commitFreeMib == null ? '—' : size(r.commitFreeMib),
    },
    {
      icon: Box,
      tone: 'blue',
      label: t('智能体内存', 'Agent memory'),
      value: data.ready ? size(r.agentMib) : '—',
    },
    {
      icon: TrendingUp,
      tone: 'gold',
      label: t('一分钟预测', 'Free in 1 min'),
      value: f.availableMib == null ? t('采样中', 'Sampling') : size(f.availableMib),
    },
  ]
  const info = !settings.guardian
    ? t('普通监控 · 不会暂停或结束进程', 'Monitoring only · No automatic pause or termination')
    : modeName(data.effective, t) +
      ' · ' +
      levels[plan.pressure] +
      ' · ' +
      active.length +
      t(' 个进程已调整', ' processes adjusted')
  const current = Array.from(tree.map.values()).find((n) => n.key === picked)
  return (
    <>
      <section className="panel plan-stats metrics">
        {metrics.map(({ icon: Icon, tone, label, value }) => (
          <div className="metric" key={label}>
            <div className="metric-label">
              <Icon className={tone} />
              {label}
            </div>
            <strong>{value}</strong>
          </div>
        ))}
      </section>
      <div className={'guard-banner ' + plan.pressure}>
        {plan.pressure === 'critical' ? <ShieldAlert /> : <ShieldCheck />}
        <div>
          <b>{info}</b>
          {plan.pressure !== 'normal' && (
            <small>
              {explainReason(plan.reason, t)}
              {f.secondsToReserve != null
                ? ' · ' + t('预计触及预留线 ', 'Reserve in ') + f.secondsToReserve + ' s'
                : ''}
              {f.commitSecondsToReserve != null
                ? ' · ' +
                  t('预计触及提交预留线 ', 'Commit reserve in ') +
                  f.commitSecondsToReserve +
                  ' s'
                : ''}
            </small>
          )}
        </div>
        {data.platform.platform === 'windows' && (
          <button
            className="text-button push"
            disabled={!active.length && !settings.guardian}
            onClick={() => restore(t, confirm)}
          >
            <RotateCcw />
            {t('解除全部限制', 'Release all')}
          </button>
        )}
      </div>
      <div className="plan-counters" aria-label={t('调度依据', 'Scheduling inputs')}>
        <span>
          {t('工作进程组', 'Worker groups')} <b>{plan.groups}</b>
        </span>
        <span>
          {t('可用优先席位', 'Priority slots')}{' '}
          <b>
            {plan.effectiveSlots} / {budget.slots}
          </b>
        </span>
        <span>
          {t('动态预留', 'RAM reserve')} <b>{size(plan.reserveMib)}</b>
        </span>
        {r.commitFreeMib != null && (
          <span>
            {t('提交预留', 'Commit reserve')} <b>{size(plan.commitReserveMib)}</b>
          </span>
        )}
        <span>
          {t('趋势', 'Trend')} <b>{trend}</b>
        </span>
      </div>
      <div className="section-head">
        <h2>
          {t('工作进程', 'Processes')} ({ordered.length})
        </h2>
        <div className="segments small push">
          {[
            ['all', t('全部', 'All')],
            ['yield', t('已调整', 'Adjusted')],
            ['protected', t('已保护', 'Protected')],
          ].map(([k, v]) => (
            <button
              key={k}
              aria-pressed={k === view}
              onClick={() => {
                setView(k)
                setShow(50)
              }}
            >
              {v}
            </button>
          ))}
        </div>
      </div>
      <div className="panel table-panel">
        <table className="schedule-table">
          <thead>
            <tr>
              <th>{t('进程', 'Process')}</th>
              <th>{t('所属智能体', 'Agent')}</th>
              <th>{t('工作集', 'Working set')}</th>
              <th>{t('调度状态', 'State')}</th>
              <th>{t('当前措施', 'Current policy')}</th>
              <th>{t('操作', 'Action')}</th>
            </tr>
          </thead>
          <tbody>
            {ordered.slice(0, show).map((d) => {
              const p = rows.get(d.pid)
              if (!p) return null
              const agent = owner(p, rows)
              const detail = measures(p, d, t)
              return (
                <tr key={rowKey(p)}>
                  <td>
                    <button className="name-link" title={p.name} onClick={() => pick(rowKey(p))}>
                      <AgentIcon name={p.name} />
                      <b>{p.name}</b>
                      <small>{p.pid}</small>
                    </button>
                  </td>
                  <td title={agent}>
                    {agent}
                    <small>
                      {roles[d.role] || roles.other}
                      {d.preferred && settings.guardian ? ' · ' + t('优先', 'Preferred') : ''}
                    </small>
                  </td>
                  <td>{size(p.memoryMib)}</td>
                  <td>
                    <Status tone={tone(d)}>{stateName(d.state, t)}</Status>
                  </td>
                  <td title={detail}>
                    <span>{detail}</span>
                    {d.error && <small className="red">{describe(d.error, t)}</small>}
                  </td>
                  <td>
                    <button className="text-button" onClick={() => pick(rowKey(p))}>
                      {p.control ? t('管理', 'Manage') : t('详情', 'Details')}
                    </button>
                  </td>
                </tr>
              )
            })}
          </tbody>
        </table>
        {!ordered.length && (
          <Empty
            icon={Activity}
            title={
              !data.ready
                ? t('正在识别进程', 'Detecting processes')
                : view === 'yield'
                  ? t('当前没有调整中的进程', 'No controls currently applied')
                  : t('没有匹配的进程', 'No matching processes')
            }
            body={t(
              '继续在原来的智能体里工作，程序会自动识别。',
              'Keep working in your usual client. Processes are detected automatically.',
            )}
          />
        )}
        {ordered.length > show && (
          <button className="more" onClick={() => setShow((v) => v + 50)}>
            {t('显示更多', 'Load more')} ({ordered.length - show})
          </button>
        )}
      </div>
      <details className="panel guard-explainer">
        <summary>
          <ChevronDown />
          <span>
            <b>{t('查看调度逻辑', 'How scheduling works')}</b>
            <small>
              {modeName(data.effective, t)} · {t('优先运行', 'Priority workers')} {plan.promoted}/
              {plan.workers} · {t('系统预留', 'Reserve')}{' '}
              {size(plan.reserveMib || Math.max(settings.reserveMib, 512))}
            </small>
          </span>
        </summary>
        <ol className="notice-list">
          <li>
            {t(
              '直接用原智能体。只有已识别的编译和测试子进程会自动让行，对话主进程、常规终端、通信服务和未核实程序不自动限速。',
              'Keep using the original client. Only recognized build and test workers are automatically adjusted. Conversation hosts, terminals, communications and unverified processes are excluded.',
            )}
          </li>
          <li>
            {t('优先位 ', 'Priority slots ')}
            {budget.slots} · {t('CPU 让行线 ', 'Worker CPU trigger ')}
            {budget.cpu}% · {t('内存预算 ', 'Memory trigger ')}
            {size(budget.memoryMib)}。
            {t(
              '有多个智能体竞争时先按进程树分配，约每 30 秒轮换。组内按策略排序。内存紧张时减少优先位，其他进程仍可运行。',
              'Slots are shared by process tree, rotating every 30 seconds under contention. Pressure can reduce slots. Other workers remain runnable.',
            )}
          </li>
          <li>
            {t(
              '根据模式、总内存和预留设置计算保护线。缺页激增、持续进度骤降并伴随缺页，或 8 秒无可见进展时尝试撤销限制，冷却 45 秒至 5 分钟。绝不自动结束进程。',
              'The reserve follows mode, installed RAM and your settings. Faults, a sustained slowdown with paging, or eight seconds without activity trigger relief for 45 seconds to five minutes. No automatic termination.',
            )}
          </li>
          <li>
            {t(
              '提交余量代表系统还能承诺的内存。驻留上限只调节物理内存，不能直接释放程序已经申请的空间。预测用最近的采样估算一分钟后剩余的物理内存。',
              'Commit headroom measures remaining system commitment. A resident limit cannot free allocations. Forecasts estimate free RAM one minute ahead from recent samples.',
            )}
          </li>
        </ol>
      </details>
      {data.platform.platform !== 'windows' && (
        <Message>
          {t(
            '该平台目前支持监控和预测，自动内存调节仅适用于 Windows。',
            'Monitoring and forecasts are available. Automatic memory control currently requires Windows.',
          )}
        </Message>
      )}
      {picked && (
        <ProcessSheet node={current} data={data} t={t} confirm={confirm} close={() => pick(null)} />
      )}
    </>
  )
}

export function Emergency({
  data,
  t,
  close,
  confirm,
  change,
}: PageProps & { close: () => void; confirm: Confirm }) {
  const [chosen, setChosen] = useState<Map<string, Proc>>(new Map())
  const [q, setQ] = useState('')
  const candidates = data.rows.filter((v) => v.control)
  const filtered = candidates.filter((p) =>
    [p.name, p.agent, p.pid].join(' ').toLowerCase().includes(q.trim().toLowerCase()),
  )
  const stale = [...chosen.keys()].some((k) => !candidates.some((r) => rowKey(r) === k))
  const submit = () => {
    const selected = [...chosen.values()]
    const name = t('强制结束所选进程', 'Force end selected processes')
    confirm({
      title: name,
      button: name,
      body:
        t(
          '仅结束手动选择的进程。结束主进程可能导致对话中断，未保存的工作可能丢失。',
          'End only the selected processes. Stopping the host can interrupt a conversation and lose unsaved work.',
        ) +
        ' ' +
        selected.map((p) => p.name + ' #' + p.pid).join(', '),
      request: {
        type: 'endSelected',
        targets: selected.map((v) => ({ pid: v.pid, birth: v.control!.birth })),
      },
    })
  }
  return (
    <Modal title={t('紧急控制', 'Emergency controls')} wide close={close} label={t('关闭', 'Close')}>
      <div className="safe-exit">
        <LifeBuoy />
        <div>
          <b>{t('进程变慢或无响应？', 'Slow or unresponsive?')}</b>
          <p>
            {t(
              '优先解除 CPU 与内存限制。智能体继续运行。',
              'Release CPU and memory limits first. Agents keep running.',
            )}
          </p>
        </div>
        <button className="button" onClick={() => restore(t, confirm)}>
          {t('恢复原设置', 'Restore settings')}
        </button>
      </div>
      {data.benchmark.active && (
        <button className="button" onClick={() => void change({ type: 'cancelBenchmark' })}>
          {t('停止内置测试', 'Stop benchmark')}
        </button>
      )}
      <div className="section-head">
        <h3>{t('手动选择要结束的进程', 'Select processes to end')}</h3>
        <label className="search push">
          <Search />
          <input
            type="search"
            aria-label={t('查找进程', 'Find processes')}
            placeholder={t('名称或 PID', 'Name or PID')}
            value={q}
            onChange={(e) => setQ(e.target.value)}
          />
        </label>
      </div>
      <div className="end-list">
        {filtered.slice(0, 200).map((v) => {
          const k = rowKey(v)
          return (
            <label key={k}>
              <input
                type="checkbox"
                checked={chosen.has(k)}
                disabled={chosen.size >= 64 && !chosen.has(k)}
                onChange={(e) => {
                  const m = new Map(chosen)
                  if (e.target.checked) m.set(k, v)
                  else m.delete(k)
                  setChosen(m)
                }}
              />
              <AgentIcon name={v.name} />
              <b>{v.name}</b>
              <span>PID {v.pid}</span>
              <span className="push">{size(v.memoryMib)}</span>
            </label>
          )
        })}
        {filtered.length === 0 && (
          <Empty title={t('没有可操作的匹配项', 'No eligible processes')} icon={Shield} />
        )}
      </div>
      {stale && (
        <Message error>
          {t('选中的进程已变化，请清空后重选。', 'Selection changed. Clear and reselect.')}
        </Message>
      )}
      <div className="dialog-actions">
        <button className="text-button" onClick={() => setChosen(new Map())}>
          {t('清空选择', 'Clear selection')}
        </button>
        <button className="button" onClick={close}>
          {t('取消', 'Cancel')}
        </button>
        <button className="button danger" disabled={!chosen.size || stale} onClick={submit}>
          {t('结束所选', 'End selected')} ({chosen.size})
        </button>
      </div>
    </Modal>
  )
}
