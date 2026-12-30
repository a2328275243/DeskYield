import { useState } from 'react'
import { File, Plus, Trash2, Shield, Clock3, Gamepad2, ChevronDown } from 'lucide-react'
import type { PageProps, Profile, Rule, Budget } from './types'
import { appRulesValid, modeName } from './domain'
import { BuildBudget } from './BuildBudget'
import { modeIcons, Range, Toggle, Message } from './ui'

export function Rules({ data, t, change }: PageProps) {
  const [profile, setProfile] = useState<Profile>(data.effective)
  const [draft, setDraft] = useState(data.settings)
  const [saving, setSaving] = useState(false)
  const edited = draft[profile]
  const profiles: Profile[] = ['work', 'game', 'idle']
  const patch = (v: Partial<Budget>) => setDraft((s) => ({ ...s, [profile]: { ...s[profile], ...v } }))
  const rule = (i: number, value: Partial<Rule>) =>
    setDraft((s) => ({ ...s, rules: s.rules.map((r, k) => (k === i ? { ...r, ...value } : r)) }))
  const invalid = !appRulesValid(draft)
  async function save() {
    setSaving(true)
    const { work, game, idle, rules, idleMinutes } = draft
    await change(
      {
        type: 'settings',
        settings: {
          ...data.settings,
          work,
          game,
          idle,
          idleMinutes,
          rules: rules.map((r) => ({ ...r, app: r.app.trim() })),
        },
      },
      t('调度规则已保存', 'Scheduling rules saved'),
    )
    setSaving(false)
  }
  return (
    <>
      <form
        onSubmit={(e) => {
          e.preventDefault()
          void save()
        }}
        className="rules-form"
      >
        <div className="profile-tabs segments">
          {profiles.map((v) => {
            const Icon = modeIcons[v]
            return (
              <button key={v} type="button" aria-pressed={profile === v} onClick={() => setProfile(v)}>
                <Icon />
                {modeName(v, t)}
              </button>
            )
          })}
        </div>
        <div className="panel budget-panel">
          <h2>
            {modeName(profile, t)}
            {t('预算', ' budget')}
          </h2>
          <div className="budget-row">
            <label htmlFor="profile-cpu">{t('CPU 让行线', 'CPU trigger')}</label>
            <Range
              value={edited.cpu}
              set={(n) => patch({ cpu: n })}
              label={t('CPU 触发阈值', 'CPU threshold')}
            />
            <div className="unit-box">
              <input
                id="profile-cpu"
                type="number"
                min={1}
                max={100}
                required
                value={edited.cpu || ''}
                onChange={(e) => patch({ cpu: +e.target.value })}
              />
              <span>%</span>
            </div>
          </div>
          <div className="budget-row">
            <label htmlFor="profile-ram">{t('工作集预算', 'RAM budget')}</label>
            <input
              id="profile-ram"
              type="number"
              min={64}
              max={4194304}
              required
              value={edited.memoryMib || ''}
              onChange={(e) => patch({ memoryMib: +e.target.value })}
            />
            <span>MiB</span>
          </div>
          <div className="budget-row">
            <label htmlFor="profile-slots">{t('优先席位', 'Priority slots')}</label>
            <input
              id="profile-slots"
              type="number"
              min={1}
              max={32}
              required
              value={edited.slots || ''}
              onChange={(e) => patch({ slots: +e.target.value })}
            />
          </div>
          {profile === 'idle' && (
            <div className="budget-row">
              <label htmlFor="profile-idle">{t('空闲阈值', 'Idle after')}</label>
              <input
                id="profile-idle"
                type="number"
                min={0}
                max={1440}
                required
                value={draft.idleMinutes}
                onChange={(e) => setDraft({ ...draft, idleMinutes: +e.target.value })}
              />
              <span>{t('分钟，0 表示关闭', 'minutes, 0 disables')}</span>
            </div>
          )}
        </div>
        <div className="section-head">
          <h2>{t('自动切换', 'Automatic switching')}</h2>
        </div>
        <div className="panel table-panel">
          <table className="rule-table">
            <thead>
              <tr>
                <th>{t('前台应用', 'Foreground application')}</th>
                <th>{t('切换至', 'Switch to')}</th>
                <th>{t('启用', 'Enabled')}</th>
                <th aria-label={t('删除', 'Remove')} />
              </tr>
            </thead>
            <tbody>
              {draft.rules.map((r, i) => {
                const Icon = modeIcons[r.mode]
                return (
                  <tr key={i}>
                    <td>
                      <label className="app-field">
                        <File />
                        <input
                          required
                          maxLength={140}
                          aria-label={t('应用文件名 ', 'App executable ') + (i + 1)}
                          placeholder="example.exe"
                          value={r.app}
                          onChange={(e) => rule(i, { app: e.target.value })}
                        />
                      </label>
                    </td>
                    <td>
                      <label className="select-wrap with-icon">
                        <Icon className="select-icon" />
                        <select
                          aria-label={t('切换至 ', 'Switch to ') + (i + 1)}
                          value={r.mode}
                          onChange={(e) => rule(i, { mode: e.target.value as Profile })}
                        >
                          {profiles.map((k) => (
                            <option key={k} value={k}>
                              {modeName(k, t)}
                            </option>
                          ))}
                        </select>
                        <ChevronDown className="caret" />
                      </label>
                    </td>
                    <td>
                      <Toggle
                        checked={r.enabled}
                        onChange={(enabled) => rule(i, { enabled })}
                        label={t('启用规则 ', 'Enable rule ') + (i + 1)}
                      />
                    </td>
                    <td>
                      <button
                        type="button"
                        className="icon-button"
                        aria-label={t('删除规则 ', 'Remove rule ') + (i + 1)}
                        onClick={() =>
                          setDraft((s) => ({ ...s, rules: s.rules.filter((_, k) => k !== i) }))
                        }
                      >
                        <Trash2 />
                      </button>
                    </td>
                  </tr>
                )
              })}
            </tbody>
          </table>
        </div>
        {invalid && (
          <Message error>
            {t(
              '请填写不重复的程序文件名，不含目录、通配符和引号。',
              'Enter a unique filename without a path, wildcard or quotes.',
            )}
          </Message>
        )}
        <div className="section-head action-row">
          <button
            type="button"
            className="button outline-primary"
            disabled={draft.rules.length >= 128}
            onClick={() =>
              setDraft((s) => ({ ...s, rules: [...s.rules, { app: '', mode: 'game', enabled: true }] }))
            }
          >
            <Plus />
            {t('添加规则', 'Add rule')}
          </button>
          <button type="submit" className="button primary push" disabled={invalid || saving}>
            {t('保存更改', 'Save changes')}
          </button>
        </div>
        <div className="rule-hints">
          <span>
            <Gamepad2 />
            {t('生效模式', 'Active profile')} · {modeName(data.effective, t)}
            {data.activity.foreground ? ' · ' + data.activity.foreground : ''}
          </span>
          <span>
            <Clock3 />
            {t(
              '自动模式按前台规则、全屏、空闲、工作模式的顺序选择。',
              'Automatic mode checks matching rules, fullscreen and idle state, then falls back to Work.',
            )}
          </span>
          <span>
            <Shield />
            {t(
              'CPU 让行线和工作集预算是自动调整的触发条件。优先席位之外的计算进程降低优先级，仍可继续运行。',
              'CPU and RAM are triggers, not per-process caps. Excess workers use lower priority and continue running.',
            )}
          </span>
          {data.platform.platform === 'linux' && (
            <span>
              {t(
                '前台检测依赖 X11 和 xprop。空闲检测需要 xprintidle。',
                'Foreground detection uses X11 and xprop. Idle detection needs xprintidle.',
              )}
            </span>
          )}
        </div>
      </form>
      <BuildBudget t={t} />
    </>
  )
}
