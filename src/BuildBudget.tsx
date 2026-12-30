import { useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { ChevronDown, CodeXml, Eye, Check, Undo2 } from 'lucide-react'
import type { T } from './types'
import { Choice, Message } from './ui'

type Client = 'codex' | 'claude'
type Preview = {
  path: string
  revision: string
  snippet: string
  current: number | null
  conflict: boolean
  proposed: number
}

function issue(raw: unknown, t: T) {
  const key = String(raw)
  const m: Record<string, string> = {
    configInvalid: t(
      '文件不可用、格式异常或超过 2 MiB。未写入。',
      'Invalid or oversized configuration. No changes were made.',
    ),
    clientMissing: t(
      '未找到此客户端的现有配置文件。请先在客户端完成初始化。',
      'Existing settings not found. Complete the client’s setup first.',
    ),
    configCancelled: t('已取消，文件未更改。', 'Cancelled. No changes were made.'),
    configChanged: t('文件已被其他程序修改，请重新预览。', 'Settings changed elsewhere. Preview again.'),
    configConflict: t(
      '现有配置中已设置环境变量。为避免覆盖，只展示示例。',
      'A custom environment already exists. Only a reference snippet is shown.',
    ),
    configWrite: t(
      '无法安全写入配置，请检查文件占用或权限。',
      'Could not safely replace the file. Check file locks and permissions.',
    ),
    unsafePath: t(
      '配置位于链接或不安全的路径，无法修改。',
      'Linked or unsafe path. Editing is unavailable.',
    ),
  }
  return m[key] ?? key
}

export function BuildBudget({ t }: { t: T }) {
  const [client, setClient] = useState<Client>('codex')
  const [jobs, setJobs] = useState(2)
  const [view, setView] = useState<Preview | null>(null)
  const [error, setError] = useState('')
  const [done, setDone] = useState('')
  const [busy, setBusy] = useState(false)
  const clear = () => {
    setView(null)
    setError('')
    setDone('')
  }
  async function load(apply: boolean) {
    if (busy || !Number.isInteger(jobs) || jobs < 1 || jobs > 16) return
    setBusy(true)
    setError('')
    setDone('')
    try {
      const next = await invoke<Preview>(
        apply ? 'apply_budget' : 'preview_budget',
        apply ? { client, jobs, revision: view?.revision } : { client, jobs },
      )
      setView(next)
      if (apply)
        setDone(
          next.current === null
            ? t(
                '已撤销并发配置。请在客户端新会话中核对。',
                'Settings restored. Verify in a new client session.',
              )
            : t(
                '已保存。新会话或重新启动客户端后生效。',
                'Saved. Restart the client or start a new session.',
              ),
        )
    } catch (e) {
      setError(issue(e, t))
      if (String(e) !== 'configCancelled') setView(null)
    } finally {
      setBusy(false)
    }
  }
  const removing = view?.current === jobs
  return (
    <details className="panel build-budget guard-explainer">
      <summary>
        <ChevronDown />
        <span>
          <b>{t('从源头减少构建并发', 'Limit build parallelism at the source')}</b>
          <small>
            {t(
              '可选 · 仅限选中的客户端，独立于自动守护',
              'Optional · Client specific, independent of automatic guard',
            )}
          </small>
        </span>
      </summary>
      <p className="help">
        {t(
          '让 Cargo、CMake、CTest 和 Rayon 在新命令中减少同时工作的线程或进程。可降低峰值内存，也可能延长构建时间。命令显式设置的并发数可能优先生效。',
          'Limit parallel work in new Cargo, CMake, CTest and Rayon commands. Peak memory can fall at the cost of longer builds. Explicit command flags can override these values.',
        )}
      </p>
      <div className="inline wrap budget-choice">
        <Choice
          value={client}
          set={(v) => {
            if (!busy) {
              clear()
              setClient(v as Client)
            }
          }}
          options={[
            ['codex', 'Codex'],
            ['claude', 'Claude Code'],
          ]}
          label={t('客户端', 'Client')}
        />
        <label>
          {t('并发数', 'Jobs')}{' '}
          <input
            type="number"
            min="1"
            max="16"
            value={jobs || ''}
            disabled={busy}
            onChange={(e) => {
              clear()
              setJobs(+e.target.value)
            }}
          />
        </label>
        <button
          type="button"
          className="button"
          onClick={() => void load(false)}
          disabled={busy || jobs < 1 || jobs > 16 || !Number.isInteger(jobs)}
        >
          <Eye />
          {t('预览配置', 'Preview settings')}
        </button>
      </div>
      {view && (
        <div className="budget-preview">
          <b className="inline">
            <CodeXml />
            {view.current
              ? t('当前并发数 ', 'Current setting ') + view.current
              : t('尚未应用', 'Not applied')}
          </b>
          <div className="mono">{view.path}</div>
          <pre>{view.snippet}</pre>
          {view.conflict ? (
            <Message error>{issue('configConflict', t)}</Message>
          ) : (
            <>
              <p className="help">
                {t(
                  '系统全局环境保持不变。在系统确认框中核对文件路径与变更。若要撤销，选择当前并发数后再预览。',
                  'Only this client is affected. Review the path and change in the native confirmation dialog. To undo, enter the current value and preview it.',
                )}
              </p>
              <button
                type="button"
                className={'button ' + (removing ? 'outline-primary' : 'primary')}
                disabled={busy}
                onClick={() => void load(true)}
              >
                {removing ? <Undo2 /> : <Check />}
                {removing ? t('撤销此配置', 'Undo profile') : t('确认文件变更', 'Review file change')}
              </button>
            </>
          )}
        </div>
      )}
      {error && <Message error>{error}</Message>}
      {done && <Message>{done}</Message>}
    </details>
  )
}
