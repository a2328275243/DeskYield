import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import {
  Archive,
  Box,
  FolderOpen,
  File,
  FileArchive,
  Grid2X2,
  Database,
  ShieldCheck,
  LockKeyhole,
  Search,
  Upload,
  Play,
  Square,
  PackageSearch,
  RefreshCw,
  Undo2,
  Trash2,
  CircleHelp,
  Copy,
  ChevronRight,
  Monitor,
  FileCode,
  Check,
  AlertTriangle,
} from 'lucide-react'
import type { Artifact, Decision, Inventory, PageProps, T } from './types'
import { describe } from './domain'
import { AgentIcon, Choice, Empty, Message, Modal } from './ui'
import { importReceipt, openApps, reveal, send } from './native'
import { Recovery } from './Recovery'
import { ProjectAccounts } from './ProjectAccounts'
import {
  bytes,
  category,
  footprint,
  groups,
  matches,
  pathName,
  shortDir,
  sourceName,
} from './artifactData'

const icons = {
  tool: Box,
  package: Box,
  cache: Database,
  file: FileCode,
  archive: FileArchive,
  registry: Grid2X2,
  app: Monitor,
}
const kinds = ['tool', 'package', 'app', 'registry', 'cache', 'archive', 'file'] as const
const initial = { items: [], revision: 0, excluded: 0 }
type Selection = { items: Artifact[]; action: Decision }
const sum = (items: Artifact[], t: T) => {
  const totals = footprint(items)
  return [
    totals.files ? bytes(totals.allocated) + t(' 磁盘', ' on disk') : '',
    totals.keys ? bytes(totals.registry) + t(' 已核实键值数据', ' verified value data') : '',
  ]
    .filter(Boolean)
    .join(' · ')
}
const actionNames = (t: T) => ({
  acknowledgeMove: t('确认新位置', 'Accept new location'),
  keep: t('保留', 'Keep'),
  reopen: t('移回待处理', 'Reopen'),
  hold: t('移入回收区', 'Set aside'),
  restore: t('还原', 'Restore'),
  purge: t('永久删除', 'Delete permanently'),
  forget: t('移除记录', 'Forget receipt'),
})

function Detail({
  item,
  t,
  close,
  choose,
  windows,
}: {
  item: Artifact
  t: T
  close: () => void
  choose: (s: Selection) => void
  windows: boolean
}) {
  const [error, setError] = useState('')
  const [copied, setCopied] = useState(false)
  const c = item.context
  const run = async (fn: () => Promise<unknown>) => {
    try {
      await fn()
    } catch (e) {
      setError(describe(String(e), t))
    }
  }
  const none = t('未核实', 'Unverified')
  return (
    <Modal wide title={item.title} close={close} label={t('关闭', 'Close')}>
      <div className="detail-top">
        <span className="inline">
          <AgentIcon name={item.agent} />
          {item.agent}
        </span>
        <span className="verified">
          <ShieldCheck />
          {sourceName(item, t)}
        </span>
      </div>
      <dl className="detail-list evidence">
        <dt>{t('会话 ID', 'Session ID')}</dt>
        <dd className="mono">
          {c.sessionId ?? none}
          {c.sessionId && (
            <button
              type="button"
              className="icon-button"
              aria-label={t('复制会话 ID', 'Copy session ID')}
              onClick={() =>
                void run(async () => {
                  await navigator.clipboard.writeText(c.sessionId!)
                  setCopied(true)
                })
              }
            >
              {copied ? <Check /> : <Copy />}
            </button>
          )}
        </dd>
        <dt>{t('会话工作区', 'Session workspace')}</dt>
        <dd>{c.workspace ?? none}</dd>
        {c.workspaceRoots.length > 1 && (
          <>
            <dt>{t('其他工作区', 'Other roots')}</dt>
            <dd>{c.workspaceRoots.filter((p) => p !== c.workspace).join(' · ')}</dd>
          </>
        )}
        <dt>{t('执行目录', 'Command directory')}</dt>
        <dd>{c.executionDir ?? t('未捕获', 'Not captured')}</dd>
        <dt>{t('执行目录所属项目', 'Execution project')}</dt>
        <dd>{c.executionProject ?? none}</dd>

        <dt>{t('创建链路', 'Creation chain')}</dt>
        <dd>
          {item.chain}
          {item.pid ? ' · PID ' + item.pid : ''}
        </dd>
        <dt>{t('创建时间', 'Created')}</dt>
        <dd>{new Date(item.at).toLocaleString()}</dd>
        {item.manifest && (
          <>
            <dt>{t('安装清单', 'Install manifest')}</dt>
            <dd>
              {t('Python 清单共 ', 'Python RECORD lists ')}
              {item.manifest.members}
              {t(
                ' 项。仅有独立创建证据的文件可出现在列表中。',
                ' entries. Each visible file requires independent creation evidence.',
              )}
            </dd>
          </>
        )}
        <dt>
          {item.registry ? t('注册表路径', 'Registry path') : t('实际落盘路径', 'Actual file path')}
        </dt>
        <dd>{pathName(item, t)}</dd>
        {item.movedFrom && (
          <>
            <dt>{t('最初创建位置', 'Created at')}</dt>
            <dd>{item.movedFrom}</dd>
          </>
        )}
        {item.uses?.length > 0 && (
          <>
            <dt>{t('关联使用记录', 'Related uses')}</dt>
            <dd>
              {item.uses.map((u) => (
                <div key={u.session + u.project} className="usage-row">
                  {u.agent} ·{' '}
                  {u.source === 'execution'
                    ? t('启动程序', 'Launched')
                    : t('重叠创建回执', 'Overlapping receipt')}{' '}
                  · {new Date(u.at).toLocaleString()}
                  <br />
                  {u.project} · {u.session}
                </div>
              ))}
            </dd>
          </>
        )}
        {item.state === 'held' && (
          <>
            <dt>{t('回收区位置', 'Held at')}</dt>
            <dd>{item.location}</dd>
          </>
        )}
        {!item.registry && (
          <>
            <dt>{t('文件大小', 'File size')}</dt>
            <dd>
              {bytes(item.length)} · {item.length.toLocaleString()} B
            </dd>
          </>
        )}
        <dt>
          {item.registry ? t('已核实值数据', 'Verified value data') : t('实际占用', 'Allocated space')}
        </dt>
        <dd>
          {item.registry && item.partial && item.length === 0
            ? none
            : bytes(item.registry ? item.length : item.allocation)}
        </dd>
      </dl>
      <p className="help box-note">
        {item.shared
          ? t(
              '其他工作区也有使用或重叠回执，已锁定直接清理。',
              'Another workspace has usage evidence or an overlapping receipt. Cleanup is locked.',
            )
          : item.needsReview
            ? t(
                '核实到同一文件移动至新位置。确认位置后仍需单独选择是否处理。',
                'The same file moved. Review this location before choosing any further action.',
              )
            : c.conflict
              ? t('检测到冲突的会话 ID，不推断归属。', 'Conflicting session IDs. No inferred owner.')
              : item.relative
                ? t(
                    '系统只报告了相对键名。已核实新建操作，根键未知，因此不允许清理。',
                    'Windows reported a relative name. Creation is confirmed, but the hive is unknown. Cleanup is disabled.',
                  )
                : item.protected
                  ? t(
                      '此项受保护，可能由多个程序共享或包含未核实内容。',
                      'Protected item. It may be shared or contain unverified data.',
                    )
                  : t(
                      '工作区归属来自已核实的会话。安装目录只表示文件存放位置。',
                      'The verified session determines the workspace. The destination only identifies where the file lives.',
                    )}
      </p>
      {error && <Message error>{error}</Message>}
      <div className="dialog-actions split">
        {item.needsReview && (
          <button
            className="button outline-primary"
            onClick={() => choose({ action: 'acknowledgeMove', items: [item] })}
          >
            {t('确认新位置', 'Accept new location')}
          </button>
        )}
        {item.state !== 'held' && (
          <button className="text-button" onClick={() => choose({ action: 'forget', items: [item] })}>
            {t('仅移除记录', 'Forget receipt only')}
          </button>
        )}
        <div className="inline">
          {item.registry ? (
            windows &&
            item.kind === 'app' && (
              <button className="button" onClick={() => void run(openApps)}>
                <Monitor />
                {t('系统应用管理', 'Installed apps')}
              </button>
            )
          ) : (
            <button className="button" onClick={() => void run(() => reveal(item.id))}>
              <FolderOpen />
              {t('打开目录', 'Open folder')}
            </button>
          )}
          <button className="button primary" onClick={close}>
            {t('完成', 'Done')}
          </button>
        </div>
      </div>
    </Modal>
  )
}

function CaptureDialog({ t, close, enable }: { t: T; close: () => void; enable: () => void }) {
  return (
    <Modal
      title={t('开启智能体创建事件采集', 'Start agent creation capture')}
      close={close}
      label={t('关闭', 'Close')}
    >
      <p>
        {t(
          'Windows 会请求一次管理员确认。只有事件采集器使用此权限，它不能接收删除或执行命令。',
          'Windows will ask for administrator approval for the read-only event collector. It cannot accept delete or launch commands.',
        )}
      </p>
      <ul className="help notice-list">
        <li>
          {t(
            '只收录受支持智能体进程链的新文件与新注册表键。不会把整个目录归给某个智能体。',
            'Only eligible creation events from supported agents are added. No whole-folder attribution.',
          )}
        </li>
        <li>
          {t(
            '普通权限下按会话 ID 核对工作区。已登记工具的启动可标记共享风险。数据库只留创建和使用元数据，不留对话或键值内容。',
            'Match workspaces locally. Launches of receipted tools can flag sharing. Only metadata is stored, never prompts or registry value contents.',
          )}
        </li>
        <li>
          {t(
            '只记录开启后的事件。停止采集或退出程序后结束，不会自动清理。',
            'Captures future events until stopped or the application exits. Nothing is automatically deleted.',
          )}
        </li>
      </ul>
      <div className="dialog-actions">
        <button className="button" onClick={close}>
          {t('取消', 'Cancel')}
        </button>
        <button className="button primary" onClick={enable}>
          {t('继续并请求权限', 'Continue to Windows')}
        </button>
      </div>
    </Modal>
  )
}

function ChoiceDialog({
  t,
  selection,
  close,
  accept,
  busy,
}: {
  t: T
  selection: Selection
  close: () => void
  accept: () => void
  busy: boolean
}) {
  const { action, items } = selection
  const names = actionNames(t)
  const copy = {
    acknowledgeMove: t(
      '只确认同一文件的新位置。原位置和新位置均不会被改动。若有共享或系统保护，限制继续生效。',
      'Accept this location without modifying any file. Shared and system protections remain in effect.',
    ),
    hold: t(
      '只移动下列已核实的单个文件或注册表叶键。回收区位于原目录或同级键下，可还原，暂不释放磁盘空间。移动依赖可能影响正在使用它的项目。',
      'Only the listed files or leaf keys will be set aside beside the originals. Space is not freed until permanent deletion. Moving a dependency may break a project.',
    ),
    purge: t(
      '永久删除后，DeskYield 无法还原。只删除已隔离并通过复核的选中项。',
      'DeskYield cannot undo this. Only selected, revalidated items in the holding area will be deleted.',
    ),
    restore: t('还原时不会覆盖同名文件或同名键。', 'Existing files and keys are never overwritten.'),
    forget: t(
      '仅删除来源记录。磁盘上的文件和注册表不会变化。',
      'Only receipt metadata is removed. The actual files and keys stay in place.',
    ),
    keep: t('保留这些内容，仍可在已保留页签重新处理。', 'Kept items can be reopened later.'),
    reopen: t('将记录放回待处理，不改变原文件。', 'Return to pending. Files will not be changed.'),
  }
  return (
    <Modal title={names[action] + ' · ' + items.length} close={close} label={t('关闭', 'Close')}>
      <p className="confirm-text">{copy[action]}</p>
      {(action === 'hold' || action === 'purge') && items.some((i) => i.kind === 'package') && (
        <Message error>
          {t(
            '选中的文件可能只是软件包的一部分。移除后可能无法使用该工具，其他项目也可能受影响。',
            'These files may represent only part of a package. Removing them can break the tool or other projects.',
          )}
        </Message>
      )}
      <strong>{sum(items, t)}</strong>
      <ul className="confirm-list">
        {items.map((i) => (
          <li key={i.id}>{pathName(i, t)}</li>
        ))}
      </ul>
      <div className="dialog-actions">
        <button className="button" onClick={close} disabled={busy}>
          {t('取消', 'Cancel')}
        </button>
        <button
          className={'button ' + (action === 'purge' || action === 'hold' ? 'danger' : 'primary')}
          onClick={accept}
          disabled={busy}
        >
          {names[action]}
        </button>
      </div>
    </Modal>
  )
}

export function Artifacts(props: PageProps) {
  const [scope, setScope] = useState<string | null | undefined>(undefined)
  const [book, setBook] = useState(false)
  if (book)
    return (
      <ProjectAccounts
        {...props}
        back={() => {
          setBook(false)
          setScope(undefined)
        }}
        open={(p) => {
          setScope(p)
          setBook(false)
        }}
      />
    )
  return (
    <InventoryView
      {...props}
      key={JSON.stringify(scope)}
      scope={scope}
      showBook={() => setBook(true)}
      clearScope={() => setScope(undefined)}
    />
  )
}
function InventoryView({
  data,
  t,
  change,
  scope,
  showBook,
  clearScope,
}: PageProps & { scope: string | null | undefined; showBook: () => void; clearScope: () => void }) {
  const [inventory, setInventory] = useState<Inventory>(initial)
  const [loading, setLoading] = useState(true)
  const [feedback, setFeedback] = useState<{ error: boolean; text: string } | null>(null)
  const [tab, setTab] = useState<Artifact['state']>('new')
  const [q, setQ] = useState('')
  const [workspace, setWorkspace] = useState('')
  const [kind, setKind] = useState('')
  const [agent, setAgent] = useState('')
  const [selected, setSelected] = useState<number[]>([])
  const [expanded, setExpanded] = useState<string[]>([])
  const [limit, setLimit] = useState(60)
  const [preview, setPreview] = useState<Artifact | null>(null)
  const [choice, setChoice] = useState<Selection | null>(null)
  const [start, setStart] = useState(false)
  const [help, setHelp] = useState(false)
  const [recovery, setRecovery] = useState(false)
  const [busy, setBusy] = useState(false)
  const revision = data.audit.revision
  const live = data.audit.live
  const windows = data.platform.platform === 'windows'
  const stopping = live.status === 'stopping'
  const recording = live.status === 'on' || live.status === 'starting' || stopping
  const order = useRef(0)
  const browsingHistory = useRef(false)
  const lastCheck = useRef(0)
  const [ready, setReady] = useState(false)
  const suppressed =
    busy ||
    !!choice ||
    !!preview ||
    help ||
    recovery ||
    start ||
    selected.length > 0 ||
    expanded.length > 0
  const newer = ready && revision > inventory.revision
  const reviewActive = useRef(false)
  useEffect(() => {
    reviewActive.current = suppressed || data.background
  }, [suppressed, data.background])
  const load = useCallback(
    async (before?: number, automatic = false) => {
      const n = ++order.current
      setLoading(true)
      try {
        const v = await send<Inventory>(
          scope !== undefined
            ? { type: 'projectFiles', project: scope, before }
            : before
              ? { type: 'earlierArtifacts', before }
              : { type: 'artifacts' },
        )
        if (order.current === n && !(automatic && reviewActive.current)) {
          lastCheck.current = performance.now()
          browsingHistory.current = Boolean(before)
          setReady(true)
          setInventory((prev) =>
            before
              ? {
                  ...v,
                  revision: prev.revision,
                  items: [...prev.items, ...v.items],
                  excluded: prev.excluded + v.excluded,
                }
              : v,
          )
          if (!before) {
            setSelected([])
            setExpanded([])
          }
        }
      } catch (e) {
        if (order.current === n) setFeedback({ error: true, text: describe(String(e), t) })
      } finally {
        if (order.current === n) setLoading(false)
      }
    },
    [t, scope],
  )
  useEffect(() => {
    // Pin the list during review. Avoid repeated disk revalidation after
    // writes or while minimized, then coalesce bursts into a single refresh.
    if (data.background || browsingHistory.current || suppressed || (ready && !newer)) return
    const delay = ready ? Math.max(0, 5000 - (performance.now() - lastCheck.current)) : 0
    const timer = window.setTimeout(() => {
      if (!browsingHistory.current && !reviewActive.current) void load(undefined, true)
    }, delay)
    return () => window.clearTimeout(timer)
  }, [load, ready, newer, data.background, suppressed])
  useEffect(() => {
    setSelected([])
    setLimit(60)
    setExpanded([])
  }, [tab, q, workspace, kind, agent])
  const all = inventory.items
  const matching = useMemo(
    () => all.filter((i) => matches(i, q, workspace, kind, agent)),
    [all, q, workspace, kind, agent],
  )
  const items = useMemo(() => matching.filter((i) => i.state === tab), [matching, tab])
  const list = useMemo(() => groups(items), [items])
  const totalsForTab = useMemo(() => footprint(items), [items])
  const projects = Array.from(new Set(all.map((i) => i.project ?? '?')))
  const agents = Array.from(new Set(all.map((i) => i.agent)))
  const selectedSet = useMemo(() => new Set(selected), [selected])
  const picked = items.filter((i) => selectedSet.has(i.id))
  const update = (entries: Artifact[], add: boolean) => {
    const ids = new Set(entries.map((e) => e.id))
    setSelected((prev) =>
      add ? Array.from(new Set([...prev, ...ids])) : prev.filter((id) => !ids.has(id)),
    )
  }
  const choose = (value: Selection) => {
    setPreview(null)
    setChoice(value)
  }
  async function apply() {
    if (!choice || busy) return
    setBusy(true)
    try {
      const r = await send<{ count: number; bytes: number; error?: string }>({
        type: 'decide',
        ids: choice.items.map((i) => i.id),
        action: choice.action,
      })
      setFeedback({
        error: !!r.error,
        text:
          actionNames(t)[choice.action] +
          ' · ' +
          r.count +
          t(' 项', ' items') +
          (r.error ? ' · ' + describe(r.error, t) : ''),
      })
      setSelected([])
    } catch (e) {
      setFeedback({ error: true, text: describe(String(e), t) })
    } finally {
      setChoice(null)
      setBusy(false)
      void load()
    }
  }
  async function sync() {
    setBusy(true)
    try {
      const v = await importReceipt()
      if (v) {
        setFeedback({
          error: !!v.error,
          text: v.error
            ? t(
                '已导入 ' + v.count + ' 条，部分未完成。',
                'Imported ' + v.count + ' receipts. Some records could not be imported. ',
              ) + describe(v.error, t)
            : v.count
              ? t('已导入 ', 'Imported ') + v.count + t(' 条核实记录', ' verified receipts')
              : t(
                  '没有找到新的可核实记录。仅接受成功新建且内容仍吻合的文件。',
                  'No new verified receipts. Only successful file additions with matching contents qualify.',
                ),
        })
        void load()
      }
    } catch (e) {
      setFeedback({ error: true, text: describe(String(e), t) })
    } finally {
      setBusy(false)
    }
  }
  const buttonGroup = (entries: Artifact[]) => {
    const guarded = entries.some((i) => i.protected)
    const actions: Decision[] =
      tab === 'new' ? ['keep', 'hold'] : tab === 'held' ? ['restore', 'purge'] : ['reopen']
    return (
      <div className="row-actions">
        {actions.map((action) => (
          <button
            disabled={busy || (guarded && action === 'hold') || entries.length > 1000}
            className={
              'button mini ' +
              (action === 'keep' ? 'outline-primary' : action === 'purge' ? 'danger-outline' : '')
            }
            key={action}
            onClick={() => choose({ items: entries, action })}
          >
            {action === 'purge' ? <Trash2 /> : action === 'restore' ? <Undo2 /> : null}
            {actionNames(t)[action]}
          </button>
        ))}
      </div>
    )
  }
  const noData = all.length === 0
  return (
    <>
      <div className="panel audit-summary">
        <div className="metric">
          <div className="metric-label">
            <File className="blue" />
            {t('已核实文件', 'Verified files')}
          </div>
          <strong>{totalsForTab.files}</strong>
        </div>
        <div className="metric">
          <div className="metric-label">
            <Database className="green" />
            {t('磁盘占用', 'Disk usage')}
          </div>
          <strong>{bytes(totalsForTab.allocated)}</strong>
        </div>
        <div className="metric">
          <div className="metric-label">
            <Grid2X2 className="violet" />
            {t('注册表值数据', 'Verified value data')}
          </div>
          <strong>{bytes(totalsForTab.registry)}</strong>
        </div>
        <div className="audit-tools">
          <button
            className="button"
            onClick={sync}
            disabled={busy}
            title={t('选择原生会话目录中的 JSONL 文件', 'Select an original session JSONL file')}
          >
            <Upload />
            {t('导入会话', 'Import session')}
          </button>
          {windows && (
            <button
              className={'button ' + (recording ? 'danger-outline' : '')}
              disabled={stopping}
              onClick={() =>
                recording ? void change({ type: 'capture', enabled: false }) : setStart(true)
              }
            >
              {recording ? <Square /> : <Play />}
              {stopping
                ? t('正在收尾', 'Finishing')
                : recording
                  ? t('停止采集', 'Stop capture')
                  : t('开启采集', 'Start capture')}
            </button>
          )}
        </div>
      </div>
      <div className="audit-note">
        <span>
          <ShieldCheck />
          {t('仅显示有创建证据的项目', 'Only verified creations are shown')}
        </span>
        <button
          className="icon-button"
          aria-label={t('归属说明', 'How attribution works')}
          onClick={() => setHelp(true)}
        >
          <CircleHelp />
        </button>
        <div className="push inline">
          <button className="text-button recovery-link" onClick={showBook}>
            <Database />
            {t('项目账单', 'Projects')}
          </button>
          <button className="text-button recovery-link" onClick={() => setRecovery(true)}>
            <Undo2 />
            {t('异常与恢复', 'Recovery review')}
          </button>
          {recording && (
            <span className="green">
              {stopping
                ? t('保存最后一批记录', 'Saving final records')
                : live.status === 'starting'
                  ? t('等待确认', 'Awaiting approval')
                  : t('采集中', 'Capturing')}
              {data.audit.pending ? ' · ' + data.audit.pending + t(' 项核实中', ' pending') : ''}
            </span>
          )}
          <button
            className="icon-button"
            onClick={() => void load()}
            disabled={loading || busy}
            aria-label={t('刷新清单', 'Refresh list')}
          >
            <RefreshCw />
          </button>
        </div>
      </div>
      {recovery && (
        <Recovery
          t={t}
          close={() => {
            setRecovery(false)
            void load()
          }}
        />
      )}
      {scope !== undefined && (
        <div className="page-note project-context">
          <span>
            {t('工作区', 'Workspace')} · {scope || t('未核实', 'Unknown')}
          </span>
          <button className="text-button" onClick={clearScope}>
            {t('查看全部项目', 'All projects')}
          </button>
        </div>
      )}
      {live.error && (
        <Message error>{t('采集异常', 'Capture issue') + ' · ' + describe(live.error, t)}</Message>
      )}
      {live.status === 'on' && (!live.registry || !live.files) && (
        <Message error>
          {!live.registry
            ? t('注册表事件不可用', 'Registry capture unavailable')
            : t('文件事件不可用', 'File capture unavailable')}
        </Message>
      )}
      {(live.dropped > 0 || data.audit.skipped > 0) && (
        <Message error>
          {t('部分事件丢失，清单可能不完整。', 'Some events were dropped. The list may be incomplete.')}
          {' · ' + (live.dropped + (data.audit.skipped || 0))}
        </Message>
      )}
      {data.audit.warning && <Message error>{describe(data.audit.warning, t)}</Message>}
      {list.some((g) => g.entry.manifest && g.items.length < g.entry.manifest.members) && (
        <div className="page-note" role="status">
          <span>
            {t(
              '部分软件包的核实数量少于安装清单总数。仅统计和处理当前分组中已核实的文件。',
              'Some packages show only part of the installation manifest. Totals and actions cover verified files in the current group only.',
            )}
          </span>
        </div>
      )}
      {feedback && <Message error={feedback.error}>{feedback.text}</Message>}
      <div className="audit-filter">
        <div className="line-tabs">
          {(['new', 'kept', 'held'] as const).map((s) => (
            <button key={s} aria-pressed={tab === s} onClick={() => setTab(s)}>
              {s === 'new'
                ? t('待处理', 'Pending')
                : s === 'held'
                  ? t('回收区', 'Set aside')
                  : t('已保留', 'Kept')}
            </button>
          ))}
        </div>
        <div className="tools">
          <label className="search">
            <Search />
            <input
              type="search"
              aria-label={t('搜索产物、路径或会话 ID', 'Search artifacts, paths or session IDs')}
              value={q}
              onChange={(e) => setQ(e.target.value)}
              placeholder={t('搜索产物、路径或会话 ID', 'Search name, path or session ID')}
            />
          </label>
          {agents.length > 1 && (
            <Choice
              value={agent}
              set={setAgent}
              label={t('智能体', 'Agent')}
              options={[
                ['', t('全部智能体', 'All agents')],
                ...agents.map((v) => [v, v] as [string, string]),
              ]}
            />
          )}
          {scope === undefined && (
            <Choice
              value={workspace}
              set={setWorkspace}
              label={t('工作区', 'Workspace')}
              options={[
                ['', t('全部项目', 'All projects')],
                ...projects.map(
                  (v) => [v, v === '?' ? t('归属未核实', 'Unverified') : v] as [string, string],
                ),
              ]}
            />
          )}
          <Choice
            value={kind}
            set={setKind}
            label={t('产物类型', 'Type')}
            options={[
              ['', t('全部类型', 'All types')],
              ...kinds.map((k) => [k, category(k, t)] as [string, string]),
            ]}
          />
        </div>
      </div>
      {newer && (browsingHistory.current || suppressed) && (
        <div className="page-note">
          <span>{t('有新的产物记录', 'New receipts available')}</span>
          <button className="text-button" disabled={busy || loading} onClick={() => void load()}>
            {t('刷新到最新', 'Refresh latest')}
          </button>
        </div>
      )}
      {inventory.nextBefore && (
        <div className="page-note">
          <span>
            {t(
              '统计和筛选仅涵盖已加载的核实条目',
              'Totals and filters cover verified items loaded so far',
            )}{' '}
            · {all.length}
          </span>
          <button
            className="text-button"
            disabled={loading}
            onClick={() => void load(inventory.nextBefore!)}
          >
            {loading ? t('核对中', 'Checking') : t('加载更早记录', 'Load earlier receipts')}
          </button>
        </div>
      )}
      {picked.length > 0 && (
        <div className="selection-bar">
          <span>
            {t('已选 ', 'Selected ')}
            {picked.length} · {sum(picked, t)}
          </span>
          {buttonGroup(picked)}
        </div>
      )}
      {tab === 'held' && (
        <p className="help">
          {t(
            '回收区使用原磁盘空间。永久删除后才能释放，已修改或被占用的项目会受到保护。',
            'Held files remain on disk. Only permanent deletion frees space. Modified or locked items are protected.',
          )}
        </p>
      )}
      <div className="panel table-panel audit-table">
        <table>
          <thead>
            <tr>
              <th>
                <input
                  type="checkbox"
                  aria-label={t('选择当前页', 'Select this page')}
                  disabled={!list.length}
                  checked={
                    list.length > 0 &&
                    list.slice(0, limit).every((g) => g.items.every((i) => selectedSet.has(i.id)))
                  }
                  onChange={(e) =>
                    update(
                      list.slice(0, limit).flatMap((g) => g.items),
                      e.target.checked,
                    )
                  }
                />
              </th>
              <th>{t('产物', 'Artifact')}</th>
              <th>{t('智能体', 'Agent')}</th>
              <th>{t('工作区 / 会话', 'Workspace / session')}</th>
              <th>{t('占用空间', 'Space')}</th>
              <th>{t('操作', 'Actions')}</th>
            </tr>
          </thead>
          <tbody>
            {list.slice(0, limit).flatMap((group) => {
              const many = group.items.length > 1
              const open = expanded.includes(group.key)
              const render = (entries: Artifact[], sub = false) => {
                const i = entries[0],
                  Icon = icons[i.kind],
                  batch = entries.length > 1
                const total = footprint(entries)
                return (
                  <tr className={sub ? 'subrow' : ''} key={(sub ? 'sub-' : 'group-') + i.id}>
                    <td>
                      <input
                        type="checkbox"
                        aria-label={t('选择 ', 'Select ') + i.title}
                        checked={entries.every((x) => selectedSet.has(x.id))}
                        onChange={(e) => update(entries, e.target.checked)}
                      />
                    </td>
                    <td>
                      <button
                        className="artifact-item"
                        onClick={() =>
                          batch
                            ? setExpanded((v) =>
                                open ? v.filter((k) => k !== group.key) : [...v, group.key],
                              )
                            : setPreview(i)
                        }
                      >
                        {batch ? (
                          <ChevronRight className={open ? 'rotate' : ''} />
                        ) : (
                          <Icon
                            className={i.registry ? 'violet' : i.kind === 'archive' ? 'gold' : 'blue'}
                          />
                        )}
                        <span>
                          <b>
                            {sub ? shortDir(i.path) : i.title}
                            {i.shared
                              ? t(' · 共享', ' · Shared')
                              : i.needsReview
                                ? t(' · 已移动', ' · Moved')
                                : ''}
                            {!sub && i.manifest
                              ? ' · ' +
                                t('已核实 ', 'verified ') +
                                entries.length +
                                '/' +
                                i.manifest.members
                              : batch
                                ? ' (' + entries.length + ')'
                                : ''}
                            {i.protected && <LockKeyhole aria-label={t('只读', 'Read only')} />}
                          </b>
                          <small title={pathName(i, t)}>{pathName(i, t)}</small>
                        </span>
                      </button>
                    </td>
                    <td>
                      <span className="artifact-agent">
                        <AgentIcon name={i.agent} />
                        {i.agent}
                      </span>
                    </td>
                    <td>
                      <button
                        className="artifact-owner"
                        title={i.project ?? ''}
                        onClick={() => setPreview(i)}
                      >
                        <b>{shortDir(i.project) || t('未核实', 'Unverified')}</b>
                        <small>
                          {i.context.sessionId
                            ? i.context.sessionId.slice(0, 8) + '…' + i.context.sessionId.slice(-5)
                            : t('无会话 ID', 'No session ID')}
                        </small>
                      </button>
                    </td>
                    <td>
                      <span className="footprint">
                        {i.registry
                          ? i.partial && i.length === 0
                            ? t('未核实', 'Unknown')
                            : bytes(i.length)
                          : bytes(total.allocated)}
                      </span>
                      {!i.registry && total.logical !== total.allocated && (
                        <small>{t('文件 ', 'File ') + bytes(total.logical)}</small>
                      )}
                    </td>
                    <td>{buttonGroup(entries)}</td>
                  </tr>
                )
              }
              return [
                render(group.items),
                ...(many && open ? group.items.map((item) => render([item], true)) : []),
              ]
            })}
          </tbody>
        </table>
        {items.length === 0 && (
          <Empty
            icon={tab === 'held' ? Archive : PackageSearch}
            title={
              loading
                ? t('核对记录中', 'Checking receipts')
                : noData
                  ? t('还没有核实的产物', 'No verified artifacts yet')
                  : t('没有匹配的项目', 'No matching items')
            }
            body={
              noData
                ? windows
                  ? t(
                      '开启采集以记录之后的创建行为，或导入带有成功创建回执的 Codex、Claude Code 会话。',
                      'Start capture for future creations, or import a Codex or Claude Code session with successful file receipts.',
                    )
                  : t(
                      '导入含有新建文件回执的 Codex 或 Claude Code 会话。',
                      'Import Codex or Claude Code sessions containing file creation receipts.',
                    )
                : t('可以切换页签或修改筛选条件。', 'Change the tab or filter.')
            }
          />
        )}
        {list.length > limit && (
          <button className="more" onClick={() => setLimit((v) => v + 60)}>
            {t('查看更多', 'Load more')}
          </button>
        )}
      </div>
      {inventory.excluded > 0 && (
        <p className="help inline">
          <AlertTriangle />
          {t(
            '已隐藏无法复核、已改变或不存在的记录。',
            'Changed, missing or unverifiable records have been hidden.',
          )}
        </p>
      )}
      {preview && (
        <Detail item={preview} t={t} close={() => setPreview(null)} choose={choose} windows={windows} />
      )}
      {choice && (
        <ChoiceDialog
          t={t}
          selection={choice}
          close={() => {
            if (!busy) setChoice(null)
          }}
          busy={busy}
          accept={() => void apply()}
        />
      )}
      {start && (
        <CaptureDialog
          t={t}
          close={() => setStart(false)}
          enable={() => {
            setStart(false)
            void change({ type: 'capture', enabled: true })
          }}
        />
      )}
      {help && (
        <Modal
          title={t('如何核对来源', 'How attribution works')}
          close={() => setHelp(false)}
          label={t('关闭', 'Close')}
        >
          <ul className="notice-list">
            <li>
              {t(
                '先按进程创建时间和父子链核实智能体，再用会话 ID 匹配本地工作区。安装路径不会决定会话归属。',
                'Process identity and lineage establish the agent. Session IDs identify the workspace independently of installation paths.',
              )}
            </li>
            <li>
              {t(
                '导入只处理原生记录中成功新增且当前内容匹配的文件。未知、冲突或缺失的会话信息不会被猜测。',
                'Imports require a successful creation receipt and matching content. Missing or conflicting conversation information is never inferred.',
              )}
            </li>
            <li>
              {t(
                '只合计当前筛选下已核实的文件。实际占用可能小于文件长度，注册表只计算核实的值数据字节，不计系统存储开销。',
                'Totals cover verified items in this view. Allocation can be smaller than file length. Registry totals exclude hive overhead.',
              )}
            </li>
            <li>
              {t(
                '移动文件不能代替卸载整个应用。请在系统应用管理中处理已注册软件。',
                'Setting files aside is not an uninstall. Use the system app manager for registered software.',
              )}
            </li>
          </ul>
        </Modal>
      )}
    </>
  )
}
