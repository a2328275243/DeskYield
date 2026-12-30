import { useEffect, useId, useLayoutEffect, useRef, useState } from 'react'
import type { ReactNode, CSSProperties } from 'react'
import {
  Activity,
  AlertTriangle,
  Bot,
  Box,
  Braces,
  ChevronDown,
  CircleCheck,
  Command,
  Cpu,
  Gamepad2,
  BriefcaseBusiness,
  Coffee,
  Zap,
  X,
  Check,
  SquareTerminal,
  Sparkle,
  Layers,
  Asterisk,
  Terminal,
  CodeXml,
  Filter,
} from 'lucide-react'
import type { LucideIcon } from 'lucide-react'
import { modeName } from './domain'
import type { Change, ConfirmAction, Mode, PageProps, T } from './types'

export function Modal({
  title,
  close,
  children,
  label,
  wide = false,
}: {
  title: string
  close: () => void
  children: ReactNode
  label: string
  wide?: boolean
}) {
  const ref = useRef<HTMLDialogElement>(null)
  const id = useId()
  useLayoutEffect(() => {
    const el = ref.current!
    el.showModal()
    return () => el.close()
  }, [])
  return (
    <dialog
      className={wide ? 'wide' : ''}
      aria-labelledby={id}
      ref={ref}
      onCancel={(e) => {
        e.preventDefault()
        close()
      }}
      onClick={(e) => {
        if (e.target === ref.current) {
          const b = e.currentTarget.getBoundingClientRect()
          if (e.clientX < b.left || e.clientX > b.right || e.clientY < b.top || e.clientY > b.bottom)
            close()
        }
      }}
    >
      <div className="dialog-head">
        <h2 id={id}>{title}</h2>
        <button type="button" className="icon-button" aria-label={label} onClick={close}>
          <X />
        </button>
      </div>
      {children}
    </dialog>
  )
}

export function Confirmation({
  action,
  t,
  change,
  close,
}: {
  action: ConfirmAction
  t: T
  change: Change
  close: () => void
}) {
  const [busy, setBusy] = useState(false)
  return (
    <Modal title={action.title} close={close} label={t('关闭', 'Close')}>
      <p className="confirm-text">{action.body}</p>
      <div className="dialog-actions">
        <button className="button" onClick={close}>
          {t('取消', 'Cancel')}
        </button>
        <button
          className={
            'button ' +
            (action.request.type === 'guardian' ||
            action.request.type === 'releaseAll' ||
            (action.request.type === 'external' && action.request.operation.action !== 'stop')
              ? 'primary'
              : 'danger')
          }
          disabled={busy}
          onClick={async () => {
            setBusy(true)
            await change(action.request, t('操作已完成', 'Action completed'))
            close()
          }}
        >
          {action.button}
        </button>
      </div>
    </Modal>
  )
}

export function Toggle({
  checked,
  onChange,
  label,
  disabled = false,
}: {
  checked: boolean
  onChange: (checked: boolean) => void
  label: string
  disabled?: boolean
}) {
  return (
    <button
      type="button"
      disabled={disabled}
      className="toggle"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      onClick={() => onChange(!checked)}
    >
      <span />
    </button>
  )
}

export function Range({
  value,
  min = 1,
  max = 100,
  set,
  label,
}: {
  value: number
  min?: number
  max?: number
  set: (n: number) => void
  label: string
}) {
  return (
    <input
      type="range"
      aria-label={label}
      value={value}
      min={min}
      max={max}
      style={{ '--pos': (100 * (value - min)) / (max - min) + '%' } as CSSProperties}
      onChange={(e) => set(+e.target.value)}
    />
  )
}

export function Choice({
  value,
  set,
  label,
  options,
  icon: Icon,
}: {
  value: string
  set: (value: string) => void
  label: string
  options: [string, string][]
  icon?: LucideIcon
}) {
  return (
    <label className={'select-wrap ' + (Icon ? 'with-icon' : '')}>
      {Icon && <Icon className="select-icon" aria-hidden />}
      <select aria-label={label} value={value} onChange={(e) => set(e.target.value)}>
        {options.map(([v, name]) => (
          <option key={v} value={v}>
            {name}
          </option>
        ))}
      </select>
      <ChevronDown aria-hidden className="caret" />
    </label>
  )
}

export const modeIcons = { auto: Zap, work: BriefcaseBusiness, game: Gamepad2, idle: Coffee }
export function ModeMenu({ data, t, change }: PageProps) {
  const [open, setOpen] = useState(false)
  const root = useRef<HTMLDivElement>(null)
  const toggle = useRef<HTMLButtonElement>(null)
  const active = data.settings.mode
  const Icon = modeIcons[active]
  const reason = {
    manual: t('手动指定', 'Manual selection'),
    app: t('应用规则', 'App rule'),
    fullscreen: t('检测到全屏窗口', 'Fullscreen window'),
    idle: t('用户空闲', 'Idle'),
    default: t('默认调度', 'Default'),
  }[data.reason]
  const text = modeName(data.effective, t) + ' · ' + reason
  useEffect(() => {
    if (!open) return
    function dismiss(e: Event) {
      if (!root.current?.contains(e.target as Node)) setOpen(false)
    }
    function key(e: KeyboardEvent) {
      if (e.key === 'Escape') {
        setOpen(false)
        toggle.current?.focus()
      }
    }
    document.addEventListener('pointerdown', dismiss)
    document.addEventListener('focusin', dismiss)
    document.addEventListener('keydown', key)
    return () => {
      document.removeEventListener('pointerdown', dismiss)
      document.removeEventListener('focusin', dismiss)
      document.removeEventListener('keydown', key)
    }
  }, [open])
  return (
    <div ref={root} className="mode">
      <button
        ref={toggle}
        className="button mode-trigger"
        title={text}
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        <Icon />
        {modeName(active, t)}
        <ChevronDown className="caret" />
      </button>
      {open && (
        <div className="mode-popup" role="group" aria-label={t('调度模式', 'Scheduling mode')}>
          {(['auto', 'work', 'game', 'idle'] as Mode[]).map((item) => {
            const Icon = modeIcons[item]
            const b = item === 'auto' ? null : data.settings[item]
            return (
              <button
                key={item}
                className={item === active ? 'chosen' : ''}
                onClick={() => {
                  setOpen(false)
                  toggle.current?.focus()
                  void change({ type: 'mode', mode: item })
                }}
              >
                <Icon />
                <span>
                  {modeName(item, t)}
                  <small>
                    {b
                      ? b.cpu + '% CPU · ' + b.memoryMib + ' MiB'
                      : t('按前台应用和空闲状态切换', 'Follow foreground and idle state')}
                  </small>
                </span>
                {item === active && <Check />}
              </button>
            )
          })}
          <div className="mode-note">
            <Activity />
            {text}
          </div>
        </div>
      )}
    </div>
  )
}

export function Status({
  tone,
  children,
}: {
  tone: 'ok' | 'warn' | 'neutral' | 'danger' | 'blue'
  children: ReactNode
}) {
  return (
    <span className={'status ' + tone}>
      <i />
      {children}
    </span>
  )
}

export function Empty({
  title,
  body,
  icon: Icon = Layers,
  children,
}: {
  title: string
  body?: string
  icon?: LucideIcon
  children?: ReactNode
}) {
  return (
    <div className="empty">
      <Icon />
      <h3>{title}</h3>
      {body && <p>{body}</p>}
      {children}
    </div>
  )
}

export function AgentIcon({ name }: { name: string }) {
  const icons: [RegExp, LucideIcon, string][] = [
    [/codex/i, Command, 'ink'],
    [/claude/i, Asterisk, 'orange'],
    [/gemini/i, Sparkle, 'violet'],
    [/opencode|terminal|cmd\.exe/i, SquareTerminal, 'terminal'],
    [/node|bun|deno/i, Box, 'green'],
    [/python|\.py/i, Braces, 'blue'],
    [/chatgpt|ai|copilot|Cursor/i, Bot, 'ink'],
    [/chrome|msedge|firefox/i, CodeXml, 'mint'],
    [/shell|bash|zsh/i, Terminal, 'terminal'],
    [/sample|deskyield/i, Activity, 'blue'],
  ]
  const [, Icon, color] = icons.find(([pattern]) => pattern.test(name)) ?? [null, Cpu, 'muted']
  return (
    <span className={'agent-icon ' + color}>
      <Icon strokeWidth={name.toLowerCase().includes('claude') ? 2.8 : 2} />
    </span>
  )
}

export function Message({ error = false, children }: { error?: boolean; children: ReactNode }) {
  return (
    <div className={'message' + (error ? ' error' : '')} role={error ? 'alert' : 'status'}>
      {error ? <AlertTriangle /> : <CircleCheck />}
      <span>{children}</span>
    </div>
  )
}

export { Filter }
