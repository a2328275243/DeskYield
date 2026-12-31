import { useRef, useState } from 'react'
import { version } from '../package.json'
import { Coverage, Updates } from './Coverage'
import {
  Download,
  LogOut,
  Plus,
  Puzzle,
  Trash2,
  Upload,
  Settings2,
  Languages,
  ShieldCheck,
} from 'lucide-react'
import { quit, saveHistory } from './native'
import { Choice, Empty, Message, Modal, Toggle } from './ui'
import type { PageProps, Settings, Manifest, ConfirmAction } from './types'
import { describe } from './domain'

const example = JSON.stringify(
  {
    version: 1,
    id: 'local-runner',
    name: 'Local Runner',
    executables: ['local-runner.exe'],
    alertMib: 2048,
  },
  null,
  2,
)
export function Plugins({ data, t, change }: PageProps) {
  const [editor, setEditor] = useState(false)
  const [json, setJson] = useState(example)
  const [err, setErr] = useState('')
  const [removing, setRemoving] = useState<string | null>(null)
  const input = useRef<HTMLInputElement>(null)
  const plugins = data.settings.plugins
  const update = (v: Settings['plugins']) =>
    change(
      { type: 'settings', settings: { ...data.settings, plugins: v } },
      t('插件设置已保存', 'Plugins saved'),
    )
  async function add() {
    try {
      const manifest: Manifest = JSON.parse(json)
      if (
        !manifest ||
        manifest.version !== 1 ||
        !Array.isArray(manifest.executables) ||
        typeof manifest.id !== 'string' ||
        !manifest.name ||
        Object.keys(manifest).some(
          (k) => !['version', 'name', 'id', 'executables', 'alertMib'].includes(k),
        )
      ) {
        throw new Error()
      }
      if (plugins.some((p) => p.manifest.id === manifest.id)) {
        setErr(describe('duplicatePlugin', t))
        return
      }
      if (await update([...plugins, { manifest, enabled: true }])) {
        setEditor(false)
        setJson(example)
      } else setErr(describe('invalidPlugin', t))
    } catch {
      setErr(describe('invalidPlugin', t))
    }
  }
  return (
    <>
      <div className="panel block">
        <div className="section-head">
          <h2>{t('进程识别插件', 'Detection plugins')}</h2>
          <button
            className="button primary push"
            onClick={() => {
              setEditor(true)
              setErr('')
            }}
          >
            <Plus />
            {t('添加插件', 'Add plugin')}
          </button>
        </div>
        <p className="help">
          {t(
            '通过 JSON 声明程序名和告警阈值。插件只扩展只读监控，不能授予清理权限，也不能成为智能体产物的来源证据。',
            'JSON manifests add executable names and alert thresholds. They enable read-only monitoring only and cannot authorize cleanup or create artifact evidence.',
          )}
        </p>
      </div>
      <Coverage t={t} data={data} />
      <div className="section-head">
        <h2>
          {t('已安装', 'Installed')} ({plugins.length})
        </h2>
      </div>
      <div className="panel table-panel">
        {!plugins.length ? (
          <Empty
            icon={Puzzle}
            title={t('暂无自定义插件', 'No custom plugins')}
            body={t(
              '可为尚未识别的工具添加精确文件名。',
              'Add exact executable names for tools that are not yet recognized.',
            )}
          />
        ) : (
          <table className="plugin-table">
            <thead>
              <tr>
                <th>{t('名称', 'Name')}</th>
                <th>{t('进程名', 'Executable')}</th>
                <th>{t('告警阈值', 'Alert')}</th>
                <th>{t('启用', 'Enabled')}</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {plugins.map((p, i) => (
                <tr key={p.manifest.id}>
                  <td>
                    <b>{p.manifest.name}</b>
                    <small>{p.manifest.id}</small>
                  </td>
                  <td>{p.manifest.executables.join(', ')}</td>
                  <td>{p.manifest.alertMib ? p.manifest.alertMib + ' MiB' : t('默认', 'Default')}</td>
                  <td>
                    <Toggle
                      label={p.manifest.name}
                      checked={p.enabled}
                      onChange={(enabled) =>
                        void update(plugins.map((v, j) => (j === i ? { ...v, enabled } : v)))
                      }
                    />
                  </td>
                  <td>
                    <button
                      className="icon-button"
                      aria-label={t('移除 ', 'Remove ') + p.manifest.name}
                      onClick={() => setRemoving(p.manifest.id)}
                    >
                      <Trash2 />
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
      {editor && (
        <Modal
          title={t('添加识别插件', 'Add detection plugin')}
          close={() => setEditor(false)}
          label={t('关闭', 'Close')}
        >
          <textarea
            aria-label={t('插件清单', 'Manifest')}
            rows={11}
            className="code-input"
            spellCheck={false}
            value={json}
            onChange={(e) => setJson(e.target.value)}
          />
          <p className="help">
            {t(
              '只匹配完整文件名。ID 使用小写字母、数字、短横线、点或下划线。',
              'Match exact filenames only. IDs can use a–z, numbers, dots, dashes and underscores.',
            )}
          </p>
          {err && <Message error>{err}</Message>}
          <input
            ref={input}
            type="file"
            accept=".json"
            hidden
            onChange={async (e) => {
              const f = e.target.files?.[0]
              if (!f) return
              if (f.size > 65536) {
                setErr(describe('invalidPlugin', t))
                return
              }
              setJson(await f.text())
              setErr('')
            }}
          />
          <div className="dialog-actions split">
            <button className="button" onClick={() => input.current?.click()}>
              <Upload />
              {t('读取 JSON', 'Read JSON')}
            </button>
            <button className="button primary" onClick={() => void add()}>
              {t('安装插件', 'Install plugin')}
            </button>
          </div>
        </Modal>
      )}
      {removing && (
        <Modal
          title={t('移除插件', 'Remove plugin')}
          close={() => setRemoving(null)}
          label={t('关闭', 'Close')}
        >
          <p>
            {t(
              '移除识别规则，不修改对应的程序。',
              'Remove the recognition rule. The matching executable is unaffected.',
            )}{' '}
            {removing}
          </p>
          <div className="dialog-actions">
            <button className="button" onClick={() => setRemoving(null)}>
              {t('取消', 'Cancel')}
            </button>
            <button
              className="button danger"
              onClick={async () => {
                if (await update(plugins.filter((v) => v.manifest.id !== removing))) setRemoving(null)
              }}
            >
              {t('移除', 'Remove')}
            </button>
          </div>
        </Modal>
      )}
    </>
  )
}

export function Preferences({
  data,
  change,
  t,
  confirm,
}: { confirm: (c: ConfirmAction) => void } & PageProps) {
  const [draft, setDraft] = useState(data.settings)
  const [error, setError] = useState('')
  const field = (patch: Partial<Settings>) => setDraft((s) => ({ ...s, ...patch }))
  const exportData = async () => {
    try {
      await saveHistory()
    } catch (e) {
      setError(describe(String(e), t))
    }
  }
  const save = async () => {
    const { policy, alertCpu, alertMib, reserveMib, minimizeToTray, startInTray } = draft
    await change(
      {
        type: 'settings',
        settings: {
          ...data.settings,
          policy,
          alertCpu,
          alertMib,
          reserveMib,
          minimizeToTray,
          startInTray,
        },
      },
      t('设置已保存', 'Settings saved'),
    )
  }
  const tray = data.platform.tray && data.platform.platform !== 'linux'
  const own = data.overhead?.current
  const previous = data.overhead?.lastTray
  const collector = data.audit.live.status === 'on' ? data.audit.live.usage : null
  return (
    <form
      className="preferences"
      onSubmit={(e) => {
        e.preventDefault()
        void save()
      }}
    >
      <div className="panel block">
        <h2 className="inline">
          <Languages />
          {t('常规', 'General')}
        </h2>
        <div className="pref">
          <span>{t('界面语言', 'Language')}</span>
          <Choice
            label="Language / 语言"
            value={data.settings.language}
            options={[
              ['zh', '简体中文'],
              ['en', 'English'],
            ]}
            set={(language) =>
              void change({
                type: 'settings',
                settings: { ...data.settings, language: language as Settings['language'] },
              })
            }
          />
        </div>
        {tray && (
          <div className="pref">
            <span>{t('关闭窗口时最小化到托盘', 'Minimize to tray on close')}</span>
            <Toggle
              label={t('最小化到托盘', 'Minimize to tray')}
              checked={draft.minimizeToTray}
              onChange={(minimizeToTray) => field({ minimizeToTray })}
            />
          </div>
        )}
        {tray && data.platform.platform === 'windows' && (
          <div className="pref">
            <span>
              {t('最小化监控页时释放界面', 'Release the view when minimizing a monitor')}
              <small>
                {t(
                  '最小化总览、进程树或进程调度后释放界面。悬停托盘图标可看占用，单击重开总览。编辑页、弹窗和搜索内容会保留。',
                  'Minimize Overview, Process tree or Scheduling to release the view. Hover over the tray icon for usage and click to reopen. Editors, dialogs and searches stay open.',
                )}
              </small>
            </span>
            <Toggle
              label={t('最小化时自动收进托盘', 'Auto-hide monitors in the tray')}
              checked={data.compactTray}
              onChange={(enabled) =>
                void change(
                  { type: 'compactTray', enabled },
                  enabled
                    ? t('已开启最小化省内存', 'Compact minimize enabled')
                    : t('已恢复普通最小化', 'Normal minimize restored'),
                )
              }
            />
          </div>
        )}
        {tray && (
          <div className="pref">
            <span>
              {t('启动时仅显示托盘图标', 'Start in the tray')}
              <small>
                {t(
                  '不会添加开机启动项。双击应用或点托盘图标可打开窗口。',
                  'Does not enable autostart. Open the app again or use the tray icon to show the window.',
                )}
              </small>
            </span>
            <Toggle
              label={t('仅托盘启动', 'Start in the tray')}
              checked={draft.startInTray}
              onChange={(startInTray) => field({ startInTray })}
            />
          </div>
        )}
      </div>
      {own && (
        <div className="panel block own-cost">
          <h2>{t('DeskYield 自身开销', 'DeskYield overhead')}</h2>
          <div className="cost-line">
            <b>{(own.cpu + (collector?.cpu ?? 0)).toFixed(2)}% CPU</b>
            <b>{(own.privateMib + (collector?.privateMib ?? 0)).toFixed(1)} MiB</b>
            <b>
              {own.instances + (collector?.instances ?? 0)}
              {t(' 个进程', ' processes')}
            </b>
          </div>
          <p className="help">
            {t(
              '私有内存与整机 CPU 占比。包含界面和可用的采集器计数，不计外部工作负载。',
              'Private memory and machine CPU share. Includes the renderer and available collector counters. Excludes external workloads.',
            )}
          </p>
          {collector && (
            <small>
              {t('采集器', 'Collector')} · {collector.privateMib.toFixed(1)} MiB ·{' '}
              {collector.cpu.toFixed(2)}% CPU
            </small>
          )}
          {(own.incomplete || collector?.incomplete) && (
            <small>
              {t(
                '部分进程无法读取，合计可能偏低。',
                'Some counters are unavailable. Totals may be low.',
              )}
            </small>
          )}
          {previous && (
            <small>
              {t('上次纯托盘采样', 'Last tray-only sample')} · {previous.privateMib.toFixed(1)} MiB ·{' '}
              {previous.cpu.toFixed(2)}% CPU
            </small>
          )}
          <small>
            {t(
              '收进托盘后只保留后台控制器。普通最小化会保留界面并请求降低内存占用。未开启守护且无生效限制时，托盘约每 10 秒采样，历史数据约每分钟写入一次。',
              'Tray mode releases the view and keeps monitoring. A normal minimize keeps the view and requests lower memory use. Tray sampling runs about every 10 seconds without guard or active limits. History is saved about once a minute.',
            )}
          </small>
        </div>
      )}
      <div className="panel block">
        <h2 className="inline">
          <Settings2 />
          {t('调度与告警', 'Scheduling and alerts')}
        </h2>
        <div className="pref">
          <span>{t('优先席位分配', 'Worker priority')}</span>
          <Choice
            value={draft.policy}
            set={(v) => field({ policy: v as Settings['policy'] })}
            label={t('优先席位分配', 'Worker priority')}
            options={[
              ['fit', t('小工作集优先', 'Smaller workers first')],
              ['fifo', t('按启动时间优先', 'Oldest first')],
            ]}
          />
        </div>
        <label className="pref">
          <span>{t('为系统保留内存', 'System memory reserve')}</span>
          <div>
            <input
              type="number"
              required
              min="0"
              max="4194304"
              value={draft.reserveMib}
              onChange={(e) => field({ reserveMib: +e.target.value })}
            />{' '}
            MiB
          </div>
        </label>
        <label className="pref">
          <span>
            {t('单进程 CPU 告警阈值', 'CPU alert per process')}
            <small>{t('连续 3 次采样达到阈值时提醒', 'Alert after three consecutive samples')}</small>
          </span>
          <div>
            <input
              type="number"
              required
              min="1"
              max="100"
              value={draft.alertCpu}
              onChange={(e) => field({ alertCpu: +e.target.value })}
            />{' '}
            %
          </div>
        </label>
        <label className="pref">
          <span>{t('单进程内存告警阈值', 'Memory alert per process')}</span>
          <div>
            <input
              type="number"
              required
              min="1"
              max="4194304"
              value={draft.alertMib}
              onChange={(e) => field({ alertMib: +e.target.value })}
            />{' '}
            MiB
          </div>
        </label>
        <div className="dialog-actions">
          <button className="button primary" type="submit">
            {t('保存更改', 'Save changes')}
          </button>
        </div>
      </div>
      <div className="panel block">
        <h2 className="inline">
          <ShieldCheck />
          {t('本地数据', 'Local data')}
        </h2>
        <p className="help">
          {t(
            '资源采样保留约 24 小时。内存预测只使用最近的本地采样。智能体产物和回收区记录单独管理。',
            'Resource history lasts about 24 hours. Predictions use recent samples only. Artifact receipts and held items are managed separately.',
          )}
        </p>
        <div className="inline wrap">
          <button className="button" type="button" onClick={() => void exportData()}>
            <Download />
            {t('导出性能记录', 'Export performance data')}
          </button>
          <button
            className="button danger-outline"
            type="button"
            disabled={data.benchmark.active}
            onClick={() =>
              confirm({
                title: t('清除性能历史', 'Clear performance history'),
                body: t(
                  '这会清除性能采样和测试结果。保留调度配置和智能体产物。',
                  'Clear samples and benchmark results. Profiles and artifact receipts are preserved.',
                ),
                button: t('清除', 'Clear'),
                request: { type: 'clearHistory' },
              })
            }
          >
            <Trash2 />
            {t('清除性能历史', 'Clear history')}
          </button>
        </div>
        {error && <Message error>{error}</Message>}
      </div>
      <Updates t={t} win={data.platform.platform === 'windows'} />
      <div className="pref">
        <small>
          DeskYield {version} · {data.platform.os} {data.platform.arch} · {data.platform.cores}
          {t(' 个逻辑核', ' logical cores')}
        </small>
        <button className="button" type="button" onClick={() => void quit()}>
          <LogOut />
          {t('退出应用', 'Quit')}
        </button>
      </div>
    </form>
  )
}
