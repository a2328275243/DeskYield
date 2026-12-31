import { useState, useEffect, useRef, useMemo } from 'react'
import {
  FolderOpen,
  ArrowLeft,
  RefreshCw,
  Database,
  ShieldCheck,
  Layers,
  MoveRight,
  ChevronRight,
  Square,
  Play,
  Search,
} from 'lucide-react'
import { send } from './native'
import { bytes, shortDir, category } from './artifactData'
import { type Bills, type Entry, accumulate, orderBills } from './billing'
import { describe } from './domain'
import { Message } from './ui'
import type { PageProps } from './types'
interface Chunk {
  rows: Entry[]
  scanned: number
  revision: number
  nextBefore: number | null
}
interface MovePage {
  moved: number
  unresolved: number
  scanned: number
  nextBefore: number | null
}
const wait = () => new Promise<void>((r) => setTimeout(r, 60))

export function ProjectAccounts({
  t,
  data,
  open,
  back,
}: PageProps & { open: (scope: string | null) => void; back: () => void }) {
  const [groups, setGroups] = useState<Bills>(new Map())
  const [q, query] = useState('')
  const [active, toggle] = useState<string | null | undefined>(undefined)
  const [scan, setScan] = useState<'bills' | 'moves' | null>(null)
  const [paused, pause] = useState(false)
  const [stale, setStale] = useState(false)
  const [notice, show] = useState('')
  const [error, fail] = useState('')
  const [progress, setProgress] = useState(0)
  const [excluded, setExcluded] = useState(0)
  const [max, limit] = useState(60)
  const revision = useRef(-1)
  const run = useRef(0)
  const background = useRef(data.background)
  useEffect(() => {
    background.current = data.background
  }, [data.background])
  const calculate = async (locate = false) => {
    const n = ++run.current
    const bills: Bills = new Map()
    fail('')
    show('')
    pause(false)
    setStale(false)
    setProgress(0)
    setExcluded(0)
    setScan(locate ? 'moves' : 'bills')
    let before: number | undefined
    let count = 0,
      moved = 0,
      unknown = 0,
      hidden = 0,
      lastUpdate = 0
    try {
      if (locate) {
        do {
          if (n !== run.current) return
          if (background.current) {
            pause(true)
            return
          }
          const page: MovePage = await send({ type: 'findMoves', before })
          if (n !== run.current) return
          before = page.nextBefore ?? undefined
          count += page.scanned
          moved += page.moved
          unknown += page.unresolved
          setProgress(count)
          if (before) await wait()
        } while (before)
        show(
          t('已核实移动 ', 'Verified moves ') +
            moved +
            ' · ' +
            t('未能确认 ', 'Unresolved ') +
            unknown +
            t('。位置改变的文件需单独确认。', ' · Review changed locations individually.'),
        )
        count = 0
      }
      setScan('bills')
      do {
        if (n !== run.current) return
        if (background.current) {
          pause(true)
          return
        }
        const page: Chunk = await send({ type: 'accounts', before })
        if (n !== run.current) return
        if (!before) revision.current = page.revision
        if (page.revision !== revision.current) setStale(true)
        accumulate(bills, page.rows)
        hidden += page.scanned - page.rows.length
        count += page.scanned
        before = page.nextBefore ?? undefined
        if (!before || performance.now() - lastUpdate > 350) {
          setGroups(new Map(bills))
          setProgress(count)
          setExcluded(hidden)
          lastUpdate = performance.now()
        }
        if (before) await wait()
      } while (before)
    } catch (e) {
      if (n === run.current) fail(describe(String(e), t))
    } finally {
      if (n === run.current) setScan(null)
    }
  }
  useEffect(() => {
    const id = setTimeout(() => void calculate(), 0)
    return () => {
      clearTimeout(id)
      run.current++
    }
  }, [])
  const ordered = useMemo(() => orderBills(groups), [groups])
  const shown = ordered.filter((b) =>
    [b.project, ...b.agents].join(' ').toLowerCase().includes(q.trim().toLowerCase()),
  )
  const total = (field: 'disk' | 'held' | 'shared' | 'values') => shown.reduce((n, b) => n + b[field], 0)
  const diskTotal = total('disk')
  const updated = stale || (!scan && revision.current >= 0 && data.audit.revision > revision.current)
  return (
    <section className="project-book">
      <div className="section-head">
        <button className="text-button inline" onClick={back}>
          <ArrowLeft />
          {t('产物清单', 'Artifacts')}
        </button>
        <h2>{t('项目资源账单', 'Project footprint')}</h2>
        <div className="push inline">
          {data.platform.platform === 'windows' && (
            <button className="button" onClick={() => void calculate(true)} disabled={!!scan}>
              <MoveRight />
              {t('核对同盘移动', 'Find moved files')}
            </button>
          )}
          {scan ? (
            <button
              className="button"
              onClick={() => {
                run.current++
                pause(true)
                setScan(null)
              }}
            >
              <Square />
              {t('停止核对', 'Stop checking')}
            </button>
          ) : (
            <button className="button outline-primary" onClick={() => void calculate()}>
              {paused ? <Play /> : <RefreshCw />}
              {paused ? t('重新统计', 'Recalculate') : t('刷新账单', 'Refresh')}
            </button>
          )}
        </div>
      </div>
      <div className="metrics panel project-metrics">
        <div className="metric">
          <div className="metric-label">
            <FolderOpen className="blue" />
            {t('工作区', 'Workspaces')}
          </div>
          <strong>{shown.filter((b) => b.project).length}</strong>
        </div>
        <div className="metric">
          <div className="metric-label">
            <Database className="green" />
            {t('已核实磁盘占用', 'Verified on disk')}
          </div>
          <strong>{bytes(total('disk'))}</strong>
        </div>
        <div className="metric">
          <div className="metric-label">
            <ShieldCheck className="violet" />
            {t('共享保护', 'Shared')}
          </div>
          <strong>{bytes(total('shared'))}</strong>
        </div>
        <div className="metric">
          <div className="metric-label">
            <Layers className="gold" />
            {t('回收区仍占用', 'Still held')}
          </div>
          <strong>{bytes(total('held'))}</strong>
        </div>
      </div>
      <div className="bill-key">
        <span>
          {t(
            '按创建会话归属，包含工作区外安装。共享和回收区已计入总量。',
            'Grouped by creating workspace, including external installs. Shared and held files are included once.',
          )}
        </span>
        <span>
          {t('已核实注册表值 ', 'Registry data ')}
          {bytes(total('values'))}
        </span>
      </div>
      {error && <Message error>{error}</Message>}
      {notice && <Message>{notice}</Message>}
      {(updated || paused || scan || excluded > 0) && (
        <div className="page-note" role="status">
          {scan
            ? scan === 'moves'
              ? t('核对移动中', 'Checking moves')
              : t('分批统计中', 'Checking receipts')
            : paused
              ? t('已暂停，结果可能不完整', 'Paused. Partial results.')
              : updated
                ? t('统计期间有新记录，刷新后可查看', 'New records available. Refresh to review.')
                : t('核对完成', 'Checked')}{' '}
          · {progress}
          {excluded > 0 ? ' · ' + t('未计入 ', 'Skipped ') + excluded : ''}
        </div>
      )}
      <div className="bill-toolbar">
        <b>{t('按占用空间排序', 'Sorted by space used')}</b>
        <label className="search">
          <Search />
          <input
            type="search"
            placeholder={t('搜索工作区或智能体', 'Search workspaces or agents')}
            aria-label={t('搜索工作区或智能体', 'Search workspaces or agents')}
            value={q}
            onChange={(e) => {
              query(e.target.value)
              limit(60)
            }}
          />
        </label>
      </div>
      <div className="panel table-panel">
        <table className="bill-table">
          <thead>
            <tr>
              <th>{t('创建工作区', 'Workspace')}</th>
              <th>{t('智能体 / 会话', 'Agents / sessions')}</th>
              <th>{t('磁盘占用', 'Disk usage')}</th>
              <th>{t('可复核项', 'For review')}</th>
              <th>{t('操作', 'Actions')}</th>
            </tr>
          </thead>
          {shown.slice(0, max).map((b) => {
            const opened = active === b.project
            const name = b.project
              ? shortDir(b.project) || b.project
              : t('工作区未核实', 'Unknown workspace')
            const share = diskTotal > 0 ? (100 * b.disk) / diskTotal : 0
            return (
              <tbody key={JSON.stringify(b.project)}>
                <tr>
                  <td>
                    <button
                      className="bill-title"
                      onClick={() => toggle(opened ? undefined : b.project)}
                      aria-expanded={opened}
                    >
                      <ChevronRight className={opened ? 'rotate' : ''} />
                      <span>
                        <b>{name}</b>
                        <small title={b.project || ''}>
                          {b.project || t('按证据保留，未猜测归属', 'Creation only')}
                        </small>
                      </span>
                    </button>
                  </td>
                  <td>
                    <b>
                      {b.agents.size} / {b.sessions.size}
                    </b>
                    <small title={[...b.agents].join(', ')}>{[...b.agents].join(' · ')}</small>
                  </td>
                  <td>
                    <b>{bytes(b.disk)}</b>
                    <progress value={share} max={100} />
                  </td>
                  <td>
                    {bytes(b.eligible)}
                    <small>
                      {t('受保护 ', 'Protected ')}
                      {b.protectedCount}
                    </small>
                  </td>
                  <td>
                    <button className="button mini outline-primary" onClick={() => open(b.project)}>
                      {t('查看明细', 'Details')}
                    </button>
                  </td>
                </tr>
                {opened && (
                  <tr>
                    <td colSpan={5} className="bill-breakdown">
                      <div className="bill-stats">
                        <span>
                          {t('文件 ', 'Files ')}
                          <b>{b.files}</b>
                        </span>
                        <span>
                          {t('工作区外 ', 'Outside ')}
                          <b>{b.outside}</b>
                        </span>
                        <span>
                          {t('注册表键 ', 'Registry keys ')}
                          <b>
                            {b.keys} · {bytes(b.values)}
                          </b>
                        </span>
                        <span>
                          {t('共享 ', 'Shared ')}
                          <b>{bytes(b.shared)}</b>
                        </span>
                        <span>
                          {t('回收区 ', 'Held ')}
                          <b>{bytes(b.held)}</b>
                        </span>
                        <span>
                          {t('待核实位置 ', 'Unresolved ')}
                          <b>{b.unresolved}</b>
                        </span>
                      </div>
                      <div className="bill-types">
                        {[...b.categories]
                          .sort((a, b) => b[1] - a[1])
                          .map(([kind, n]) => (
                            <span key={kind}>
                              {category(kind, t)} · {bytes(n)}
                            </span>
                          ))}
                      </div>
                      <small>
                        {t('最近创建 ', 'Latest creation ')}
                        {new Date(b.newest).toLocaleString()} ·{' '}
                        {t('最近核实使用 ', 'Latest verified use ')}
                        {b.lastUse ? new Date(b.lastUse).toLocaleString() : t('无记录', 'No record')}
                      </small>
                    </td>
                  </tr>
                )}
              </tbody>
            )
          })}
        </table>
        {!shown.length && !scan && !error && (
          <div className="recovery-ok">
            {t('暂无匹配的已核实产物', 'No verified receipts match this view')}
          </div>
        )}
      </div>
      {shown.length > max && (
        <button className="text-button" onClick={() => limit((n) => n + 60)}>
          {t('显示更多', 'Show more')}
        </button>
      )}
      <p className="help">
        {t(
          '仅统计已通过核验的创建记录。可复核项是尚未保留或隔离的未受保护文件，不能保证全部可删除或释放等量空间。缺少使用记录也可能是采集未开启。',
          'Only verified receipts count. Reviewable files still require inspection. Available space after deletion can differ. A missing usage record may mean capture was off.',
        )}
      </p>
    </section>
  )
}
