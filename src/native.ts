import { invoke } from '@tauri-apps/api/core'
import { useCallback, useEffect, useRef, useState } from 'react'
import { describe } from './domain'
import type { Change, Notice, Request, Snapshot } from './types'

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown
  }
}
export const native = typeof window.__TAURI_INTERNALS__ !== 'undefined'
export function send<T>(request: Request) {
  return invoke<T>('dispatch', { request })
}
export const quit = () => invoke<void>('quit_app')
export const saveHistory = () => invoke<boolean>('save_history')
export const importReceipt = () => invoke<{ count: number } | null>('import_session')
export const reveal = (id: number) => invoke<void>('reveal_folder', { id })
export const openApps = () => invoke<void>('installed_apps')

export function useEngine() {
  const [data, setData] = useState<Snapshot | null>(null)
  const [error, setError] = useState('')
  const [notice, notify] = useState<Notice | null>(null)
  const inflight = useRef(0)
  const seq = useRef(0)
  const alive = useRef(true)
  const lang = useRef('zh')
  const refresh = useCallback(async (force = false) => {
    if (!native || (!force && inflight.current)) return
    inflight.current++
    const order = ++seq.current
    try {
      const snapshot = await send<Snapshot>({ type: 'snapshot' })
      if (alive.current && seq.current === order) {
        lang.current = snapshot.settings.language
        setData(snapshot)
        setError('')
      }
    } catch (e) {
      if (alive.current && order === seq.current) setError(String(e))
    } finally {
      inflight.current--
    }
  }, [])
  useEffect(() => {
    alive.current = true
    void refresh(true)
    const id = window.setInterval(
      () => {
        if (!document.hidden) void refresh()
      },
      data?.background ? 10000 : data?.ready && !data.benchmark.active ? 2000 : 550,
    )
    const visibility = () => {
      if (!document.hidden) void refresh()
    }
    document.addEventListener('visibilitychange', visibility)
    // A minimized WebView2 can still report visible. Restore promptly without
    // keeping foreground-rate IPC active throughout the minimized period.
    if (data?.background) {
      window.addEventListener('focus', visibility)
      window.addEventListener('resize', visibility)
    }
    return () => {
      alive.current = false
      window.clearInterval(id)
      document.removeEventListener('visibilitychange', visibility)
      window.removeEventListener('focus', visibility)
      window.removeEventListener('resize', visibility)
    }
  }, [refresh, data?.ready, data?.benchmark.active, data?.background])
  useEffect(() => {
    if (!notice) return
    const id = window.setTimeout(() => notify(null), notice.error ? 6500 : 3200)
    return () => window.clearTimeout(id)
  }, [notice])
  const change: Change = useCallback(
    async (request, success) => {
      try {
        await send(request)
        await refresh(true)
        if (success) notify({ text: success, error: false })
        return true
      } catch (e) {
        notify({ text: describe(String(e), (zh, en) => (lang.current === 'zh' ? zh : en)), error: true })
        return false
      }
    },
    [refresh],
  )
  return { data, error, notice, notify, change, refresh }
}
