import { useCallback, useEffect, useRef, useState } from 'react'
import {
  LayoutGrid,
  Network,
  Layers,
  SlidersHorizontal,
  ChartNoAxesColumn,
  PackageSearch,
  Puzzle,
  Settings,
  Shield,
  RefreshCw,
  Square,
  Menu,
  X,
  TriangleAlert,
  Monitor,
  ShieldCheck,
} from 'lucide-react'
import { compactView, native, useEngine } from './native'
import { canReleaseView } from './telemetryData'
import { describe, modeName } from './domain'
import type { ConfirmAction, Page, T } from './types'
import { Confirmation, Message, ModeMenu } from './ui'
import { Processes } from './Processes'
import { Scheduling, Emergency } from './Scheduling'
import { Rules } from './Rules'
import { Benchmark } from './Benchmark'
import { Plugins, Preferences } from './Preferences'
import { Artifacts } from './Artifacts'

const nav = [
  ['overview', LayoutGrid, '总览', 'Overview'],
  ['schedule', Layers, '进程调度', 'Scheduling'],
  ['tree', Network, '进程树', 'Process tree'],
  ['artifacts', PackageSearch, '智能体产物', 'Agent artifacts'],
  ['rules', SlidersHorizontal, '调度规则', 'Rules'],
  ['bench', ChartNoAxesColumn, '性能对比', 'Benchmark'],
  ['plugins', Puzzle, '插件', 'Plugins'],
  ['settings', Settings, '设置', 'Settings'],
] as const
export default function App() {
  const engine = useEngine()
  const { data, error, change, notice, notify, refresh } = engine
  const [page, setPage] = useState<Page>('overview')
  const [drawer, setDrawer] = useState(false)
  const [urgent, setUrgent] = useState(false)
  const [confirm, setConfirm] = useState<ConfirmAction | null>(null)
  const lang = data?.settings.language ?? 'zh'
  const t: T = useCallback((cn, en) => (lang === 'zh' ? cn : en), [lang])
  const scroll = useRef<HTMLElement>(null)
  useEffect(() => {
    if (
      !data?.background ||
      !data.compactTray ||
      data.benchmark.active ||
      urgent ||
      confirm ||
      drawer ||
      error
    )
      return
    const timer = window.setTimeout(() => {
      if (
        !canReleaseView(
          page,
          !!document.querySelector('dialog[open]'),
          Array.from(document.querySelectorAll<HTMLInputElement>('input[type="search"]')).some(
            (el) => !!el.value,
          ),
        )
      )
        return
      // The desktop checks the current window state again on the UI thread.
      void compactView().catch(() => {})
    }, 950)
    return () => window.clearTimeout(timer)
  }, [data?.background, data?.compactTray, data?.benchmark.active, page, urgent, confirm, drawer, error])
  useEffect(() => {
    document.documentElement.lang = lang === 'zh' ? 'zh-CN' : 'en'
  }, [lang])
  useEffect(() => {
    scroll.current?.scrollTo(0, 0)
  }, [page])
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setDrawer(false)
      if (document.querySelector('dialog[open]')) return
      if (e.altKey && /^[1-8]$/.test(e.key)) {
        e.preventDefault()
        setPage(nav[Number(e.key) - 1][0])
      }
    }
    document.addEventListener('keydown', key)
    return () => document.removeEventListener('keydown', key)
  }, [])
  if (!native)
    return (
      <div className="startup">
        <img src="/mark.png" alt="" />
        <h1>DeskYield</h1>
        <p>请在桌面程序中打开，以访问本机进程。</p>
        <p className="help">Open the desktop application to connect to the local engine.</p>
      </div>
    )
  if (!data)
    return (
      <div className="startup">
        <img src="/mark.png" alt="" />
        <h1>DeskYield</h1>
        {error ? (
          <>
            <Message error>{error}</Message>
            <button className="button" onClick={() => void refresh(true)}>
              重新连接 · Retry
            </button>
          </>
        ) : (
          <p className="help">正在连接本机 · Connecting</p>
        )}
      </div>
    )
  const enabled = data.settings.guardian
  const guarding = data.plan.entries.filter(
    (x) => x.priority || x.memoryPriority || x.residentMib !== null,
  ).length
  const toggleGuard = () => {
    if (data.platform.platform !== 'windows') {
      setPage('schedule')
      return
    }
    setConfirm({
      title: enabled
        ? t('关闭自动守护', 'Turn off automatic guard')
        : t('开启自动守护', 'Enable automatic guard'),
      body: enabled
        ? t(
            '恢复本次自动设置的优先级和工作集限制。手动上限单独保留。',
            'Restore automatic priorities and working sets. Manual caps stay in effect.',
          )
        : t(
            '只对已识别的编译和测试子进程调整优先级与驻留内存。对话、终端和通信服务保持运行。缺页激增或持续没有进度时，先解除自动限制，不会自动结束进程。',
            'Adjust priorities and resident memory for known compiler and test workers. Conversations and communication services stay runnable. High faults or lack of progress relax controls. Nothing is automatically terminated.',
          ),
      button: enabled ? t('关闭守护', 'Turn off') : t('确认开启', 'Enable guard'),
      request: { type: 'guardian', enabled: !enabled },
    })
  }
  const props = { data, change, t }
  const title = nav.find((n) => n[0] === page)!
  const goto = (p: Page) => {
    setPage(p)
    setDrawer(false)
  }
  return (
    <div className={'shell ' + (drawer ? 'drawer ' : '') + (lang === 'en' ? 'en' : 'zh')}>
      {drawer && (
        <button
          className="scrim"
          aria-label={t('关闭导航', 'Close navigation')}
          onClick={() => setDrawer(false)}
        />
      )}
      <aside className="rail">
        <div className="brand">
          <img src="/mark.png" alt="" />
          <span>DeskYield</span>
        </div>
        <nav aria-label={t('主导航', 'Main navigation')}>
          {nav.map(([key, Icon, zh, en]) => (
            <button
              key={key}
              title={t(zh, en)}
              aria-label={t(zh, en)}
              aria-current={page === key ? 'page' : undefined}
              onClick={() => goto(key)}
              className={key === 'settings' ? 'settings-link' : ''}
            >
              <Icon strokeWidth={1.85} />
              <span>{t(zh, en)}</span>
              {key === 'schedule' && guarding > 0 && <small>{guarding}</small>}
              {key === 'artifacts' && data.audit.live.status === 'on' && <i className="dot" />}
            </button>
          ))}
        </nav>
        <div className="machine">
          <i className={'dot ' + (error ? 'red' : '')} />
          <div>
            <b>{error ? t('连接中断', 'Disconnected') : t('本机在线', 'Local engine online')}</b>
            <small>
              {data.platform.os} · {data.platform.arch}
            </small>
          </div>
        </div>
      </aside>
      <div className="work">
        <header>
          <button
            className="icon-button mobile-toggle"
            aria-label={t('打开导航', 'Open navigation')}
            onClick={() => setDrawer(true)}
          >
            <Menu />
          </button>
          <h1>{t(title[2], title[3])}</h1>
          <ModeMenu {...props} />
          <button
            className={'button guard-trigger ' + (enabled ? 'guard-on' : 'primary')}
            onClick={toggleGuard}
            aria-label={
              data.platform.platform !== 'windows'
                ? t('监控模式', 'Monitoring')
                : enabled
                  ? t('守护中', 'Guard on')
                  : t('开启守护', 'Enable guard')
            }
          >
            {enabled ? <ShieldCheck /> : <Shield />}
            <span>
              {data.platform.platform !== 'windows'
                ? t('监控模式', 'Monitoring')
                : enabled
                  ? t('守护中', 'Guard on')
                  : t('开启守护', 'Enable guard')}
            </span>
          </button>
        </header>
        <main ref={scroll}>
          {error && (
            <Message error>
              {t('无法连接本机。显示上次采样数据。', 'Connection lost. Showing the last sample.') +
                ' ' +
                error}
            </Message>
          )}
          {data.warning && <Message error>{describe(data.warning, t)}</Message>}
          {(page === 'overview' || page === 'tree') && (
            <Processes key={page} data={data} t={t} deep={page === 'tree'} confirm={setConfirm} />
          )}
          {page === 'schedule' && <Scheduling {...props} confirm={setConfirm} />}
          {page === 'rules' && <Rules {...props} />}
          {page === 'bench' && <Benchmark {...props} />}
          {page === 'plugins' && <Plugins {...props} />}
          {page === 'artifacts' && <Artifacts {...props} />}
          {page === 'settings' && <Preferences {...props} confirm={setConfirm} />}
        </main>
        <footer>
          <button
            className="update"
            onClick={() => void refresh(true)}
            title={data.reading.at ? new Date(data.reading.at).toLocaleTimeString() : ''}
          >
            <RefreshCw />
            {t('每 2 秒更新', 'Updates every 2 s')}
          </button>
          {data.plan.pressure === 'critical' && (
            <button className="text-button red" onClick={() => goto('schedule')}>
              {t('内存压力高', 'Low memory')}
            </button>
          )}
          {data.settings.mode === 'auto' && data.effective !== 'work' && (
            <button className="foot-mode" onClick={() => goto('rules')}>
              <Monitor />
              {modeName(data.effective, t)}
            </button>
          )}
          {data.audit.live.status === 'on' && (
            <button className="foot-mode" onClick={() => goto('artifacts')}>
              <ShieldCheck />
              {t('采集中', 'Capturing')}
            </button>
          )}
          {data.compactTray &&
            canReleaseView(page, false, false) &&
            data.plan.pressure !== 'critical' &&
            data.audit.live.status !== 'on' && (
              <button
                className="foot-mode compact-hint"
                onClick={() => goto('settings')}
                title={t(
                  '最小化后轻点托盘图标可重开。点击前往设置。',
                  'Click the tray icon to reopen. Change this in Settings.',
                )}
              >
                {t('最小化到托盘 · 设置', 'Tray settings')}
              </button>
            )}
          <button className="stop" onClick={() => setUrgent(true)}>
            <Square />
            {t('紧急停止', 'Emergency stop')}
          </button>
        </footer>
      </div>
      {notice && (
        <div
          className={'toast ' + (notice.error ? 'error' : '')}
          role={notice.error ? 'alert' : 'status'}
        >
          {notice.error ? <TriangleAlert /> : <ShieldCheck />}
          <span>{notice.text}</span>
          <button
            className="icon-button"
            aria-label={t('关闭通知', 'Dismiss')}
            onClick={() => notify(null)}
          >
            <X />
          </button>
        </div>
      )}
      {urgent && (
        <Emergency
          {...props}
          confirm={(a) => {
            setUrgent(false)
            setConfirm(a)
          }}
          close={() => setUrgent(false)}
        />
      )}
      {confirm && <Confirmation action={confirm} t={t} change={change} close={() => setConfirm(null)} />}
    </div>
  )
}
