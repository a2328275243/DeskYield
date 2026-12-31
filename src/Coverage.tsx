import { useState } from 'react'
import { Search, Download, ExternalLink } from 'lucide-react'
import { describe } from './domain'
import type { T, Snapshot } from './types'
import { checkVersion, releasePage, type Release } from './native'
import { AgentIcon, Message } from './ui'

const observed = new Set([
  'Codex',
  'Codex Desktop',
  'Claude Code',
  'Gemini CLI',
  'DeepSeek Harness',
  'TRAE CLI',
  'iFlow CLI',
  'Qwen Code',
  'Kimi Code',
  'Qoder CLI',
  'CodeBuddy',
])
const workspace = new Set([
  'Codex',
  'Claude Code',
  'OpenCode',
  'DeepSeek Harness',
  'Qwen Code',
  'Kimi Code',
  'CodeBuddy',
  'Qoder CLI',
  'iFlow CLI',
])
const sessionOnly = new Set(['TRAE CLI', 'Gemini CLI'])
const receipt = new Set(['Codex', 'Claude Code'])
export function Coverage({ data, t }: { data: Snapshot; t: T }) {
  const [filter, set] = useState('')
  const live = new Set(data.rows.map((p) => p.agent).filter(Boolean))
  const names = data.clients.filter((n) => n.toLowerCase().includes(filter.trim().toLowerCase()))
  const win = data.platform.platform === 'windows'
  return (
    <details className="client-scope panel">
      <summary>
        {t('客户端兼容性', 'Client coverage')} · {data.clients.length}
      </summary>
      <p className="help">
        {t(
          '“入口实测”表示发布前在 Windows 核对过真实进程或版本查询。完整会话、工具归属和进程控制需要额外证据及权限。仅在本机检测到的客户端显示绿点。',
          'A tested entry was observed on Windows before release. Sessions, attribution and process controls require additional evidence and permissions. Green dots indicate live clients.',
        )}
      </p>
      <label className="search coverage-search">
        <Search />
        <input
          type="search"
          value={filter}
          onChange={(e) => set(e.target.value)}
          placeholder={t('搜索客户端', 'Find a client')}
          aria-label={t('搜索客户端', 'Find a client')}
        />
      </label>
      <div className="table-panel coverage-list">
        <table>
          <thead>
            <tr>
              <th>{t('客户端', 'Client')}</th>
              <th>{t('Windows 识别', 'Windows detection')}</th>
              <th>{t('会话关联', 'Session')}</th>
              <th>{t('创建证据', 'Creations')}</th>
            </tr>
          </thead>
          <tbody>
            {names.map((name) => {
              const cli = workspace.has(name) || sessionOnly.has(name) || name === 'Cursor Agent'
              return (
                <tr key={name}>
                  <td>
                    <span className="inline">
                      <AgentIcon name={name} />
                      <b>{name}</b>
                      {live.has(name) && <i className="dot" title={t('运行中', 'Detected')} />}
                    </span>
                  </td>
                  <td>
                    {observed.has(name) ? t('入口实测', 'Entry tested') : t('规则适配', 'Rule only')}
                  </td>
                  <td>
                    {workspace.has(name)
                      ? t('可核对工作区', 'Workspace lookup')
                      : sessionOnly.has(name)
                        ? t('仅 ID', 'ID only')
                        : '—'}
                  </td>
                  <td>
                    {win && cli ? t('CLI 事件', 'CLI events') : ''}
                    {win && cli && receipt.has(name) ? ' + ' : ''}
                    {receipt.has(name) ? t('回执', 'Receipts') : !win || !cli ? '—' : ''}
                  </td>
                </tr>
              )
            })}
          </tbody>
        </table>
        {!names.length && <p className="help">{t('没有匹配的客户端', 'No matching clients')}</p>}
      </div>
      <p className="help">
        {t(
          'CLI 事件只支持符合要求的安装位置和启动入口。工作区关联需要 ID 及本机会话记录。使用某个模型并不等于使用对应厂商的客户端。',
          'CLI events require a supported local entry point. Workspace lookup needs a session ID and a matching local record. Names reflect the client, not the model provider.',
        )}
      </p>
    </details>
  )
}

export function Updates({ t, win }: { t: T; win: boolean }) {
  const [checking, busy] = useState(false)
  const [release, set] = useState<Release | null>(null)
  const [error, fail] = useState('')
  const check = async () => {
    busy(true)
    fail('')
    set(null)
    try {
      set(await checkVersion())
    } catch (e) {
      fail(describe(String(e), t))
    } finally {
      busy(false)
    }
  }
  return (
    <section className="panel block updates">
      <h2 className="inline">
        <Download />
        {t('版本与更新', 'Updates')}
      </h2>
      <p className="help">
        {win
          ? t(
              '仅在点击检查后连接 GitHub，查询公开版本信息。不会上传进程、工作区或会话数据。',
              'Only an explicit check requests public release metadata from GitHub. No process, workspace or session data is sent.',
            )
          : t('可以在 GitHub 查看各平台可用版本。', 'Check GitHub for builds for your platform.')}
      </p>
      <div className="inline wrap">
        {win && (
          <button type="button" className="button" onClick={() => void check()} disabled={checking}>
            {checking ? t('检查中', 'Checking') : t('检查更新', 'Check for updates')}
          </button>
        )}
        <button
          type="button"
          className="button"
          onClick={() => void releasePage().catch((e) => fail(describe(String(e), t)))}
        >
          <ExternalLink />
          {t('GitHub 发布页', 'GitHub releases')}
        </button>
        {release && (
          <b>
            {release.newer ? t('发现新版本', 'Update available') : t('没有更新版本', 'No newer build')} ·{' '}
            {release.version}
            {release.preview ? t(' 候选版', ' prerelease') : ''}
          </b>
        )}
      </div>
      {error && <Message error>{error}</Message>}
      <p className="help">
        {t(
          '候选版尚未签名。升级前请核对 SHA-256，先处理回收区中的文件，再退出旧版并手动安装。',
          'Preview builds are unsigned. Verify SHA-256, resolve held items and exit the current version before a manual upgrade.',
        )}
      </p>
    </section>
  )
}
