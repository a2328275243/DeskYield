import { useEffect, useMemo, useRef, useState } from 'react'
import {
  AlertTriangle,
  ChevronDown,
  ChevronRight,
  Search,
  Network,
  Gauge,
  MemoryStick,
} from 'lucide-react'
import type { ConfirmAction, Directive, PageProps, T, Request } from './types'
import { describe, elapsed, forest, pct, size, visible, stateName, explainReason } from './domain'
import type { Filter, TreeNode } from './domain'
import { AgentIcon, Choice, Empty, Filter as FilterIcon, Modal, Range, Status } from './ui'
import { Telemetry } from './Telemetry'

function RowStatus({ node, state, t }: { node: TreeNode; state?: Directive; t: T }) {
  if (node.alerts.length) return <Status tone="danger">{t('需关注', 'Review')}</Status>
  if (state?.state === 'cooldown' || state?.state === 'denied')
    return <Status tone="warn">{stateName(state.state, t)}</Status>
  if (node.row.control?.limit)
    return (
      <Status tone="warn">
        {t('上限 ', 'Cap ')}
        {node.row.control.limit}%
      </Status>
    )
  if (state?.residentMib || state?.priority || state?.memoryPriority)
    return <Status tone="warn">{t('调度中', 'Adjusted')}</Status>
  if (node.row.control) return <Status tone="ok">{t('运行中', 'Running')}</Status>
  return <Status tone="neutral">{t('只读', 'Read only')}</Status>
}
type Action = 'limit' | 'resident' | 'releaseResident' | 'restoreSoft' | 'release' | 'stop'
type Approval = (a: ConfirmAction) => void
function ask(n: TreeNode, action: Action, value: number, t: T, confirm: Approval) {
  const p = n.row
  if (!p.control) return
  const [title, desc] = {
    stop: [
      t('结束进程', 'End process'),
      t(
        '将强制结束这个进程。若属于对话主进程，将中断会话并可能丢失未保存的内容。',
        'Force-stop this process. Ending a conversation host can interrupt the session and lose unsaved work.',
      ),
    ],
    limit: [
      t('设置 CPU 上限', 'Set CPU cap'),
      value +
        t(
          '% 整机 CPU。已有子进程不会被追溯限制。过低的限额可能延迟响应。',
          '% of machine CPU. Existing children are unaffected. A very low cap may delay responses.',
        ),
    ],
    release: [
      t('解除 CPU 限速', 'Release CPU cap'),
      t('保留进程运行并解除 CPU 上限。', 'Remove the CPU cap while keeping the process alive.'),
    ],
    resident: [
      t('设置驻留上限', 'Set resident cap'),
      value +
        t(
          ' MiB。只限制驻留在物理内存的页面，不限制总申请量。上限过低会拖慢进程。缺页激增或长时间无进度时会自动放宽。',
          ' MiB. This caps resident pages, not total allocations. Low caps can slow a process. Heavy faults or stalled progress trigger release.',
        ),
    ],
    releaseResident: [
      t('恢复内存设置', 'Restore memory policy'),
      t(
        '恢复 Windows 原工作集设置。自动守护开启时，后续仍按压力动态调整。',
        'Restore the original working set. Automatic guard may adjust it later if enabled.',
      ),
    ],
    restoreSoft: [
      t('恢复软上限', 'Restore soft limit'),
      t(
        '这个进程原本使用软上限。DeskYield 设过硬上限，数值随后被外部改写。保留当前 ' +
          (p.control.systemResidentMib ?? 0).toFixed(2) +
          ' MiB 目标值，允许 Windows 根据需要让进程使用更多物理内存。若你在其他工具中主动设置了硬上限，请取消。',
        'This process originally used a soft limit. The hard cap set by DeskYield was later changed externally. Keep the current ' +
          (p.control.systemResidentMib ?? 0).toFixed(2) +
          ' MiB target and allow Windows to exceed it. Cancel if the hard cap was intentional.',
      ),
    ],
  }[action]
  const request: Request = {
    type: 'external',
    pid: p.pid,
    birth: p.control.birth,
    operation:
      action === 'limit'
        ? { action, cpu: value }
        : action === 'resident'
          ? { action, mib: value }
          : action === 'restoreSoft'
            ? { action, change: value }
            : { action },
  }
  confirm({ title, button: title, body: p.name + ' · PID ' + p.pid + ' · ' + desc, request })
}
export function Processes({
  data,
  t,
  deep,
  confirm,
}: {
  data: PageProps['data']
  t: T
  deep: boolean
  confirm: (action: ConfirmAction) => void
}) {
  const [q, setQ] = useState('')
  const [filter, setFilter] = useState<Filter>('all')
  const [expanded, setExpanded] = useState<Set<string>>(new Set())
  const [current, setCurrent] = useState<string | null>(null)
  const [limit, setLimit] = useState(100)
  const input = useRef<HTMLInputElement>(null)
  const seeded = useRef(false)
  const { roots, map } = useMemo(() => forest(data.rows), [data.rows])
  const detailed = Array.from(map.values()).find((n) => n.key === current)
  useEffect(() => {
    if (!seeded.current && roots.length > 0 && !deep) {
      const first = roots.find((r) => r.children.length)
      if (first) setExpanded(new Set([first.key]))
      seeded.current = true
    }
  }, [roots, deep])
  useEffect(() => {
    function focus(e: KeyboardEvent) {
      if (e.key === '/' && !document.querySelector('dialog[open]') && e.target !== input.current) {
        e.preventDefault()
        input.current?.focus()
      }
    }
    document.addEventListener('keydown', focus)
    return () => document.removeEventListener('keydown', focus)
  }, [])
  const flat = useMemo(
    () => visible(roots, filter, q, expanded, deep),
    [roots, filter, q, expanded, deep],
  )
  const toggle = (n: TreeNode) =>
    setExpanded((old) => {
      const next = new Set(old)
      if (next.has(n.key)) next.delete(n.key)
      else next.add(n.key)
      return next
    })
  const warning = roots.filter((n) => n.alerts.length > 0).length
  const states = new Map(data.plan.entries.map((v) => [v.pid, v]))
  return (
    <>
      <Telemetry data={data} t={t} agents={deep} />
      <div className="section-head process-head">
        <h2>
          {deep ? t('进程列表', 'Processes') : t('智能体', 'Agents')}{' '}
          <span>({deep ? data.rows.length : roots.length})</span>
        </h2>
        {warning > 0 && (
          <button className="warn-link" onClick={() => setFilter('alerts')}>
            <AlertTriangle />
            {warning}
            {t(' 组需关注', ' groups to check')}
          </button>
        )}
        <div className="tools">
          <label className="search">
            <Search />
            <input
              type="search"
              ref={input}
              aria-label={t('搜索进程或 PID', 'Search processes or PID')}
              placeholder={t('搜索进程或 PID', 'Search process or PID')}
              value={q}
              onChange={(e) => setQ(e.target.value)}
            />
          </label>
          <Choice
            value={filter}
            set={(v) => setFilter(v as Filter)}
            icon={FilterIcon}
            label={t('状态筛选', 'Status filter')}
            options={[
              ['all', t('全部状态', 'All states')],
              ['workers', t('计算进程', 'Compute workers')],
              ['observed', t('只读进程', 'Read only')],
              ['alerts', t('需关注', 'Review')],
            ]}
          />
        </div>
      </div>
      <div className="panel table-panel">
        <table className="process-table">
          <thead>
            <tr>
              <th>{t('名称', 'Name')}</th>
              <th>{t('状态', 'Status')}</th>
              <th>CPU</th>
              <th>{t('内存', 'Memory')}</th>
              <th className="duration-col">{t('运行时间', 'Uptime')}</th>
              <th className="port-col">{t('端口', 'Ports')}</th>
              <th>{t('操作', 'Actions')}</th>
            </tr>
          </thead>
          <tbody>
            {flat.slice(0, limit).map(({ node: n, level, open, branch }) => {
              const p = n.row
              return (
                <tr
                  key={n.key}
                  className={level ? 'subrow' : 'main-row'}
                  onDoubleClick={() => setCurrent(n.key)}
                >
                  <td>
                    <div
                      className="proc-name"
                      style={{ paddingLeft: Math.min(level, deep ? 5 : 3) * 1.35 + 'rem' }}
                    >
                      {level > 0 && <i className="joint" aria-hidden />}
                      {branch ? (
                        <button
                          className="expand"
                          aria-label={(open ? t('折叠 ', 'Collapse ') : t('展开 ', 'Expand ')) + n.name}
                          aria-expanded={open}
                          onClick={() => toggle(n)}
                          disabled={!!q.trim() || filter === 'alerts'}
                        >
                          {open ? <ChevronDown /> : <ChevronRight />}
                        </button>
                      ) : (
                        <span className="expand-gap" />
                      )}
                      <button
                        className="name-link"
                        title={n.name + ' · PID ' + p.pid}
                        onClick={() => setCurrent(n.key)}
                      >
                        <AgentIcon name={n.name} />
                        <b>{n.name}</b>
                        <small>PID {p.pid}</small>
                      </button>
                    </div>
                  </td>
                  <td>
                    <RowStatus node={n} t={t} state={states.get(p.pid)} />
                  </td>
                  <td>{pct(n.cpu)}</td>
                  <td>{size(n.memory)}</td>
                  <td className="duration-col">{elapsed(p.elapsed)}</td>
                  <td className="port-col">
                    <button
                      title={n.ports.join(', ')}
                      className="port-link"
                      onClick={() => setCurrent(n.key)}
                    >
                      {n.ports.length
                        ? n.ports[0].replace(/^(?:TCP|UDP)\s+/i, '') +
                          (n.ports.length > 1 ? ' +' + (n.ports.length - 1) : '')
                        : '—'}
                    </button>
                  </td>
                  <td>
                    <div className="process-actions">
                      <button
                        className="text-button"
                        aria-label={t('查看进程 ', 'Inspect process ') + p.pid}
                        onClick={() => setCurrent(n.key)}
                      >
                        {p.control ? t('管理', 'Manage') : t('详情', 'Details')}
                      </button>
                      {p.control && (
                        <button
                          className="text-button stop-process"
                          aria-label={t('结束进程 ', 'End process ') + p.pid}
                          onClick={() => ask(n, 'stop', 0, t, confirm)}
                        >
                          {t('结束', 'End')}
                        </button>
                      )}
                    </div>
                  </td>
                </tr>
              )
            })}
          </tbody>
        </table>
        {!flat.length && (
          <Empty
            icon={Network}
            title={
              !data.ready
                ? t('正在识别进程', 'Detecting processes')
                : roots.length
                  ? t('没有匹配的进程', 'No matching processes')
                  : t('未发现运行中的智能体', 'No running agents detected')
            }
            body={
              !data.ready
                ? ''
                : roots.length
                  ? t('试试其他进程名、PID 或端口。', 'Try another name, PID or port.')
                  : t(
                      '照常使用你的智能体，识别到客户端后会自动显示。',
                      'Detected clients appear here as you use them.',
                    )
            }
          />
        )}
        {flat.length > limit && (
          <button className="more" onClick={() => setLimit((v) => v + 100)}>
            {t('显示更多进程', 'Show more processes')} ({flat.length - limit})
          </button>
        )}
      </div>
      {deep && (
        <p className="help">
          {t(
            '父行汇总整棵子树。管理和结束操作只针对所选进程，点击名称查看单项数据。',
            'Parent totals include descendants. Open a row to control the selected process.',
          )}
        </p>
      )}
      {data.platform.portStatus === 'unavailable' && (
        <p className="help">{t('系统未提供端口信息。', 'Port data is unavailable.')}</p>
      )}
      {current && (
        <ProcessSheet
          node={detailed}
          data={data}
          close={() => setCurrent(null)}
          confirm={confirm}
          t={t}
        />
      )}
    </>
  )
}
export function ProcessSheet({
  node: n,
  data,
  t,
  close,
  confirm,
}: {
  node?: TreeNode
  data: PageProps['data']
  t: T
  close: () => void
  confirm: Approval
}) {
  const [cpu, setCpu] = useState(n?.row.control?.limit ?? 25)
  const [mib, setMib] = useState(
    n?.row.control?.residentCapMib ?? Math.max(256, Math.ceil((n?.row.memoryMib ?? 256) / 128) * 128),
  )
  const [active, setActive] = useState<'cpu' | 'memory'>('cpu')
  if (!n)
    return (
      <Modal title={t('进程已结束', 'Process ended')} close={close} label={t('关闭', 'Close')}>
        <p>{t('身份已失效，请刷新列表。', 'The selected identity is no longer valid.')}</p>
      </Modal>
    )
  const p = n.row,
    c = p.control
  const externalCap =
    c && !c.residentCapMib && c.systemResidentMib && c.systemResidentMib > 0 ? c.systemResidentMib : null
  const maxResident = Math.min(4194304, Math.floor(externalCap ?? 4194304))
  const capConflict = externalCap != null && mib > maxResident
  const state = data.plan.entries.find((v) => v.pid === p.pid)
  const perform = (act: Action, value = 0) =>
    ask(n, act, value, t, (a) => {
      close()
      confirm(a)
    })
  return (
    <Modal title={n.name} close={close} label={t('关闭', 'Close')} wide>
      <div className="detail-top">
        <span className="mono">
          {p.name} · PID {p.pid}
        </span>
        <RowStatus node={n} state={state} t={t} />
      </div>
      <dl className="detail-list">
        <dt>{t('本进程', 'Process')}</dt>
        <dd>
          {pct(p.cpu)} CPU · {p.privateMib === undefined && size(p.memoryMib) + ' · '}
          {elapsed(p.elapsed)}
        </dd>
        {p.privateMib !== undefined && (
          <>
            <dt>{t('本进程内存', 'Process memory')}</dt>
            <dd className="commit-breakdown">
              {t('工作集', 'Working set')} <b>{size(p.memoryMib)}</b> · {t('私有提交', 'Private commit')}{' '}
              <b>{size(p.privateMib)}</b>
            </dd>
          </>
        )}
        <dt>{t('子树合计', 'Subtree')}</dt>
        <dd>
          {pct(n.cpu)} CPU · {size(n.memory)} · {n.count}
          {t(' 个进程', ' processes')}
        </dd>
        {externalCap != null && (
          <>
            <dt>{t('Windows 驻留上限', 'Windows working-set cap')}</dt>
            <dd className="system-cap">
              <span>
                {externalCap.toFixed(2)} MiB · {t('DeskYield 未接管', 'Outside DeskYield control')}
              </span>
              {c?.softRecovery !== undefined && (
                <button
                  type="button"
                  className="text-button"
                  onClick={() => perform('restoreSoft', c.softRecovery)}
                >
                  {t('恢复软上限', 'Restore soft limit')}
                </button>
              )}
            </dd>
          </>
        )}
        <dt>{t('父进程', 'Parent PID')}</dt>
        <dd>{p.parent ?? '—'}</dd>
        <dt>{t('本进程端口', 'Local ports')}</dt>
        <dd>{p.ports.join(', ') || '—'}</dd>
        <dt>{t('整棵子树端口', 'Tree ports')}</dt>
        <dd>{n.ports.join(', ') || '—'}</dd>
        {state && (
          <>
            <dt>{t('调度依据', 'Policy')}</dt>
            <dd>
              {stateName(state.state, t)} · {explainReason(state.reason, t)}
              {state.faultRate != null ? ' · ' + state.faultRate + t(' 次缺页/秒', ' faults/s') : ''}
            </dd>
          </>
        )}
        {n.alerts.length > 0 && (
          <>
            <dt>{t('资源提醒', 'Alerts')}</dt>
            <dd className="gold">{n.alerts.map((v) => describe(v, t)).join(' · ')}</dd>
          </>
        )}
      </dl>
      {c ? (
        <div className="external-control">
          <div className="segments small">
            <button aria-pressed={active === 'cpu'} onClick={() => setActive('cpu')}>
              <Gauge />
              {t('CPU 上限', 'CPU cap')}
            </button>
            <button aria-pressed={active === 'memory'} onClick={() => setActive('memory')}>
              <MemoryStick />
              {t('驻留内存', 'Resident memory')}
            </button>
          </div>
          {active === 'cpu' ? (
            <>
              <div className="field-inline limit-value">
                <span>
                  {t('本进程当前上限', 'Current process cap')} ·{' '}
                  {c.limit ? c.limit + '%' : t('未设置', 'None')}
                </span>
                <strong>{cpu}%</strong>
              </div>
              <Range value={cpu} max={99} set={setCpu} label={t('此进程 CPU 上限', 'Process CPU cap')} />
              <p className="help">
                {t(
                  'Windows 按处理器周期分配限额，与按运行时间统计的 CPU 百分比可能有差异。仅作用于选中进程及后续继承限额的子进程。请为对话主进程保留响应余量。',
                  'Windows limits CPU cycles. CPU time readings can differ. Only this process and future inheriting children share the cap. Leave headroom for conversation hosts.',
                )}
              </p>
            </>
          ) : (
            <>
              <div className="field-inline limit-value">
                <label htmlFor="ws">{t('工作集上限', 'Resident set cap')} · MiB</label>
                <input
                  id="ws"
                  type="number"
                  min={64}
                  max={Math.max(64, maxResident)}
                  disabled={maxResident < 64}
                  placeholder={maxResident < 64 ? '—' : undefined}
                  value={maxResident < 64 ? '' : mib || ''}
                  onChange={(e) => setMib(+e.target.value)}
                />
              </div>
              {externalCap !== null && c.softRecovery !== undefined && (
                <p className="box-note help" role="status">
                  {t(
                    '上限被外部改写。发现后 5 分钟内，可核对原模式并决定是否恢复软上限。',
                    'An external quota change was detected. Review the previous mode within 5 minutes to decide whether to restore it.',
                  )}
                </p>
              )}
              {externalCap !== null && c.softRecovery === undefined && (
                <p className="box-note help" role="status">
                  {maxResident < 64
                    ? t(
                        '已有上限低于 64 MiB。请在设置该上限的程序中放宽限制。DeskYield 会保留当前设置。',
                        'The existing cap is below 64 MiB. Relax it in the application that set it. DeskYield will preserve the current setting.',
                      )
                    : t(
                        'Windows 已有硬上限。手动上限不能超过 ' +
                          maxResident +
                          ' MiB，解除后恢复原设置。',
                        'Windows already enforces a hard cap. Set at most ' +
                          maxResident +
                          ' MiB. Release restores the prior setting.',
                      )}
                </p>
              )}
              <p className="help">
                {t('当前工作集', 'Current working set')} {size(p.memoryMib)} ·{' '}
                {t('DeskYield 上限', 'DeskYield cap')}{' '}
                {c.residentCapMib ? size(c.residentCapMib) : t('未设置', 'None')}
              </p>
              <p className="help">
                {t(
                  '驻留上限只约束工作集，不会释放已申请的虚拟内存。私有提交与工作集不能相加。建议优先调节计算子进程，保留对话主进程。',
                  'A resident cap only affects the working set. Private commit can remain high. Never add these two figures together. Prefer adjusting compute workers over the conversation host.',
                )}
              </p>
            </>
          )}
          <div className="dialog-actions">
            <button className="button danger-outline" onClick={() => perform('stop')}>
              {t('结束进程', 'End process')}
            </button>
            {active === 'cpu' && c.limit && (
              <button className="button" onClick={() => perform('release')}>
                {t('解除限速', 'Release cap')}
              </button>
            )}
            {active === 'memory' && c.residentCapMib && (
              <button className="button" onClick={() => perform('releaseResident')}>
                {t('解除内存限制', 'Release memory cap')}
              </button>
            )}
            <button
              className="button primary"
              disabled={
                active === 'memory' &&
                (!Number.isInteger(mib) || mib < 64 || mib > 4194304 || maxResident < 64 || capConflict)
              }
              onClick={() => (active === 'cpu' ? perform('limit', cpu) : perform('resident', mib))}
            >
              {active === 'cpu' ? t('应用限速', 'Apply CPU cap') : t('应用内存限制', 'Apply memory cap')}
            </button>
          </div>
        </div>
      ) : (
        <p className="box-note help">
          {t(
            '当前平台、进程权限或来源仅支持观察。',
            'Platform, permissions or provenance restrict this entry to monitoring.',
          )}
        </p>
      )}
    </Modal>
  )
}
