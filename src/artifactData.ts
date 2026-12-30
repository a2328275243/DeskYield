import type { Artifact, T } from './types.ts'

export function bytes(n: number) {
  if (n < 1024) return n + ' B'
  const pow = Math.min(4, Math.floor(Math.log(n) / Math.log(1024)))
  return (n / 1024 ** pow).toFixed(2) + ' ' + ['B', 'KiB', 'MiB', 'GiB', 'TiB'][pow]
}
export function shortDir(s: string | null) {
  return s?.split(/[\\/]/).filter(Boolean).at(-1) ?? ''
}
export function pathName(a: Artifact, t: T) {
  return a.relative ? t('相对键名', 'Relative key') + ' · ' + a.path.slice(4) : a.path
}
export function category(k: Artifact['kind'], t: T) {
  return {
    file: t('文件', 'File'),
    cache: t('缓存', 'Cache'),
    package: t('软件包', 'Package'),
    tool: t('工具及安装包', 'Tools & installers'),
    archive: t('压缩包', 'Archive'),
    registry: t('注册表键', 'Registry key'),
    app: t('应用注册', 'Application registration'),
  }[k]
}
export function sourceName(a: Artifact, t: T) {
  return {
    kernelFile: t('Windows 文件创建事件', 'Windows file creation'),
    kernelKey: t('Windows 新建键事件', 'Windows registry key creation'),
    codexPatch: t('Codex 新增文件回执', 'Codex file addition'),
    claudeWrite: t('Claude Code 文件创建回执', 'Claude Code file creation'),
  }[a.origin]
}
export function footprint(items: Artifact[]) {
  let logical = 0,
    allocated = 0,
    registry = 0,
    files = 0,
    keys = 0
  for (const a of items) {
    if (a.registry) {
      registry += a.length
      keys++
    } else {
      logical += a.length
      allocated += a.allocation
      files++
    }
  }
  return { logical, allocated, registry, files, keys }
}
export interface ArtifactGroup {
  key: string
  entry: Artifact
  items: Artifact[]
}
// Two copies with the same package name in different installations or
// sessions must never share a single bulk-cleanup button.
function packageRoot(item: Artifact) {
  const path = item.path.replace(/\\/g, '/')
  const parts = path.split('/')
  const index = Math.max(
    parts.map((v) => v.toLowerCase()).lastIndexOf('node_modules'),
    parts.map((v) => v.toLowerCase()).lastIndexOf('site-packages'),
  )
  if (index >= 0) return parts.slice(0, index + (parts[index + 1]?.startsWith('@') ? 3 : 2)).join('/')
  const meta = parts.findIndex((v) => v.endsWith('.dist-info'))
  return parts.slice(0, meta >= 0 ? meta + 1 : -1).join('/')
}
export function groups(list: Artifact[]) {
  const m = new Map<string, ArtifactGroup>()
  for (const item of list) {
    const key =
      item.kind === 'package'
        ? JSON.stringify([
            item.agent,
            item.project,
            item.context.sessionId,
            item.context.executionProject,
            item.rootPid,
            item.manifest ? ['record', item.manifest.id] : packageRoot(item),
            item.title,
            item.state,
            item.protected,
          ])
        : String(item.id)
    const group = m.get(key)
    if (group) group.items.push(item)
    else m.set(key, { key, entry: item, items: [item] })
  }
  return Array.from(m.values())
}
export function matches(a: Artifact, query: string, workspace: string, kind: string, agent: string) {
  if (workspace && workspace !== (a.project ?? '?')) return false
  if (kind && kind !== a.kind) return false
  if (agent && a.agent !== agent) return false
  if (!query.trim()) return true
  const tags = [
    a.agent,
    a.title,
    a.path,
    a.chain,
    a.project,
    a.context.sessionId,
    a.context.executionDir,
    a.context.executionProject,
    ...a.context.workspaceRoots,
  ]
    .join(' ')
    .toLowerCase()
  return query
    .toLowerCase()
    .trim()
    .split(/\s+/)
    .every((q) => tags.includes(q))
}
