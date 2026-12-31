import { invoke } from '@tauri-apps/api/core'
import { useCallback, useEffect, useRef, useState } from 'react'
import { describe } from './domain'
import { mergeHistory, pollRequest } from './telemetryData'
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
export interface Release {
  version: string
  newer: boolean
  preview: boolean
}
export const checkVersion = () => invoke<Release>('check_version')
export const releasePage = () => invoke<void>('release_page')
export const compactView = () => invoke<void>('compact_view')
export const saveHistory = () => invoke<boolean>('save_history')
export const importReceipt = () => invoke<{ count: number; error?: string } | null>('import_session')
export const reveal = (id: number) => invoke<void>('reveal_folder', { id })
export const openApps = () => invoke<void>('installed_apps')

export function useEngine() {
  const [data, setData] = useState<Snapshot | null>(null)
  const [error, setError] = useState('')
  const [notice, notify] = useState<Notice | null>(null)
  const inflight = useRef(0)
  const seq = useRef(0)
  const alive = useRef(true)
  const latest = useRef<Snapshot | null>(null)
  const lang = useRef('zh')
  const refresh = useCallback(async (force = false) => {
    if (!native || (!force && inflight.current)) return
    inflight.current++
    const order = ++seq.current
    try {
      const previous = latest.current
      let snapshot = await send<Snapshot>(pollRequest(previous))
      if (alive.current && seq.current === order) {
        const merged = mergeHistory(previous, snapshot)
        if (merged === null) {
          // A missing anchor cannot be repaired from partial data.
          snapshot = await send<Snapshot>({ type: 'snapshot' })
          if (!alive.current || seq.current !== order) return
        } else {
          snapshot.history = merged
        }
        latest.current = snapshot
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
        if (!document.hidden || (data?.compactTray && !data.background)) void refresh()
      },
      data?.background ? 10000 : data?.ready && !data.benchmark.active ? 2000 : 550,
    )
    const visibility = () => {
      if (!document.hidden || data?.compactTray) void refresh()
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
  }, [refresh, data?.ready, data?.benchmark.active, data?.background, data?.compactTray])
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
