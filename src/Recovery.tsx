import { useEffect, useState } from 'react'
import { Copy, RefreshCw, ShieldAlert, CheckCircle2 } from 'lucide-react'
import { send } from './native'
import { describe } from './domain'
import type { T } from './types'
import { Modal, Message } from './ui'

interface Issue {
  id: number
  agent: string
  project: string | null
  original: string
  held: string
  reason: 'changed' | 'missing' | 'locked' | 'occupied' | 'pendingMove' | 'destinationUnknown'
  registry: boolean
  at: number
}
interface Page {
  issues: Issue[]
  nextBefore: number | null
}
export function Recovery({ t, close }: { t: T; close: () => void }) {
  const [items, setItems] = useState<Issue[]>([])
  const [more, setMore] = useState<number | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const [copied, setCopied] = useState<number | null>(null)
  const why = {
    changed: t('内容或身份已变化', 'Contents or identity changed'),
    missing: t('隔离对象已不可见', 'Held item unavailable'),
    locked: t('无法核验隔离对象', 'Could not verify the held item'),
    occupied: t('原位置已被占用', 'Original location occupied'),
    pendingMove: t('移动状态待确认', 'Move status unresolved'),
    destinationUnknown: t('无法确认还原位置', 'Restore location unavailable'),
  }
  const read = async (before?: number) => {
    setBusy(true)
    setError('')
    try {
      const r = await send<Page>({ type: 'recovery', before })
      setItems((prev) => (before ? [...prev, ...r.issues] : r.issues))
      setMore(r.nextBefore)
    } catch (e) {
      setError(describe(String(e), t))
    } finally {
      setBusy(false)
    }
  }
  useEffect(() => {
    void read()
  }, [])
  return (
    <Modal title={t('异常与恢复', 'Recovery review')} close={close} label={t('关闭', 'Close')} wide>
      <p className="help recovery-intro">
        {t(
          '这里保留异常隔离记录的历史位置。请核对后手动处理，原位置被占用时先另存同名内容，再重新核验。此处不会覆盖、删除或执行文件。',
          'These are historical locations. Save any conflicting item separately and check again. This view never overwrites, deletes or runs files.',
        )}
      </p>
      {error && <Message error>{error}</Message>}
      {!busy && !error && !items.length && (
        <div className="recovery-ok">
          <CheckCircle2 />
          {more
            ? t('本批未发现异常', 'No issues on this page')
            : t('本次检查未发现异常隔离记录', 'No unresolved held items found')}
        </div>
      )}
      <div className="recovery-list">
        {items.map((i) => (
          <article key={i.id} className="recovery-card">
            <div className="inline">
              <ShieldAlert />
              <b>{why[i.reason]}</b>{' '}
              <span className="push">
                {i.agent} · {new Date(i.at).toLocaleDateString()}
              </span>
            </div>
            <dl className="detail-list evidence">
              <dt>{t('会话工作区', 'Workspace')}</dt>
              <dd>{i.project || t('未核实', 'Unverified')}</dd>
              <dt>{t('原始位置', 'Original')}</dt>
              <dd>{i.original}</dd>
              <dt>{t('隔离位置', 'Held at')}</dt>
              <dd>{i.held}</dd>
            </dl>
            <button
              className="button mini"
              onClick={async () => {
                try {
                  await navigator.clipboard.writeText(i.held)
                  setCopied(i.id)
                } catch {
                  setError(t('可选择位置文字手动复制', 'Select the path and copy it manually'))
                }
              }}
            >
              <Copy />
              {copied === i.id ? t('已复制', 'Copied') : t('复制隔离位置', 'Copy held location')}
            </button>
          </article>
        ))}
      </div>
      <div className="dialog-actions">
        {more && (
          <button className="button" disabled={busy} onClick={() => void read(more)}>
            {t('检查更早记录', 'Check older items')}
          </button>
        )}
        <button className="button" disabled={busy} onClick={() => void read()}>
          <RefreshCw />
          {busy ? t('核验中', 'Checking') : t('重新核验', 'Check again')}
        </button>
        <button className="button primary" onClick={close}>
          {t('完成', 'Done')}
        </button>
      </div>
    </Modal>
  )
}
