import type { Artifact } from './types.ts'
export interface Entry {
  project: string | null
  agent: string
  session: string | null
  at: number
  lastUsed: number | null
  kind: Artifact['kind']
  disk: number
  bytes: number
  registry: boolean
  state: Artifact['state']
  blocked: boolean
  outside: boolean | null
  shared: boolean
  unresolved: boolean
}
export interface Bill {
  project: string | null
  agents: Set<string>
  sessions: Set<string>
  files: number
  keys: number
  values: number
  disk: number
  logical: number
  held: number
  shared: number
  sharedCount: number
  outside: number
  eligible: number
  protectedCount: number
  unresolved: number
  newest: number
  lastUse: number
  categories: Map<Artifact['kind'], number>
}
export type Bills = Map<string | null, Bill>
export function accumulate(target: Bills, entries: Entry[]) {
  for (const i of entries) {
    const b: Bill = target.get(i.project) ?? {
      project: i.project,
      agents: new Set(),
      sessions: new Set(),
      files: 0,
      keys: 0,
      values: 0,
      disk: 0,
      logical: 0,
      held: 0,
      shared: 0,
      sharedCount: 0,
      outside: 0,
      eligible: 0,
      protectedCount: 0,
      unresolved: 0,
      newest: 0,
      lastUse: 0,
      categories: new Map(),
    }
    b.agents.add(i.agent)
    if (i.session) b.sessions.add(i.agent + '#' + i.session)
    b.newest = Math.max(b.newest, i.at)
    b.lastUse = Math.max(b.lastUse, i.lastUsed || 0)
    if (i.blocked) b.protectedCount++
    if (i.unresolved) b.unresolved++
    if (i.registry) {
      b.keys++
      b.values += i.bytes
    } else {
      b.disk += i.disk
      b.files++
      b.logical += i.bytes
      if (i.outside) b.outside++
      if (i.state === 'held') b.held += i.disk
      if (i.shared) {
        b.shared += i.disk
        b.sharedCount++
      }
      if (i.state === 'new' && !i.blocked && !i.shared && !i.unresolved) b.eligible += i.disk
      b.categories.set(i.kind, (b.categories.get(i.kind) || 0) + i.disk)
    }
    target.set(i.project, b)
  }
}
export function orderBills(items: Bills) {
  return Array.from(items.values()).sort((a, b) => b.disk - a.disk || b.newest - a.newest)
}
