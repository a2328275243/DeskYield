export type Profile = 'work' | 'game' | 'idle'
export type Mode = 'auto' | Profile
export type Page =
  'overview' | 'tree' | 'schedule' | 'artifacts' | 'rules' | 'bench' | 'plugins' | 'settings'
export type Language = 'zh' | 'en'
export type T = (cn: string, en: string) => string

export interface Budget {
  cpu: number
  memoryMib: number
  slots: number
}
export interface Rule {
  app: string
  mode: Profile
  enabled: boolean
}
export interface Manifest {
  version: 1
  id: string
  name: string
  executables: string[]
  alertMib?: number | null
}
export interface Installed {
  enabled: boolean
  manifest: Manifest
}
export interface Settings {
  language: Language
  mode: Mode
  work: Budget
  game: Budget
  idle: Budget
  idleMinutes: number
  reserveMib: number
  policy: 'fifo' | 'fit'
  alertCpu: number
  alertMib: number
  minimizeToTray: boolean
  startInTray: boolean
  guardian: boolean
  rules: Rule[]
  plugins: Installed[]
}

export interface PlatformInfo {
  os: string
  arch: string
  cores: number
  platform: 'windows' | 'linux' | 'macos'
  tray: boolean
  portStatus: string
}
export interface Reading {
  at: number
  cpu: number
  usedMib: number
  totalMib: number
  availableMib: number
  agentCpu: number
  agentMib: number
  commitFreeMib: number | null
  commitLimitMib: number | null
}
export interface Proc {
  control?: {
    birth: string
    limit: number | null
    residentCapMib: number | null
    systemResidentMib?: number | null
    softRecovery?: number
  } | null
  pid: number
  parent: number | null
  name: string
  agent: string | null
  worker: boolean
  started: number
  elapsed: number
  cpu: number
  memoryMib: number
  privateMib?: number
  ports: string[]
  alerts: string[]
}
export interface Directive {
  role: string
  preferred: boolean
  waitedSecs: number
  cooldownSecs: number
  guardGroup: number | null
  pid: number
  state: 'watch' | 'normal' | 'protected' | 'yield' | 'manual' | 'cooldown' | 'denied'
  reason: string
  residentMib: number | null
  priority: boolean
  memoryPriority: boolean
  faultRate: number | null
  staleSecs: number
  error: string | null
}
export interface Plan {
  groups: number
  effectiveSlots: number
  commitReserveMib: number
  pressure: 'normal' | 'approaching' | 'tight' | 'critical'
  reason: string
  reserveMib: number
  workers: number
  promoted: number
  entries: Directive[]
  forecast: {
    samples: number
    availableMib: number | null
    secondsToReserve: number | null
    rateMibS: number | null
    commitRateMibS: number | null
    commitSecondsToReserve: number | null
    stability: 'steady' | 'short' | 'noisy' | 'collecting' | ''
  }
}
export interface ResultRow {
  startedAt: number
  endedAt: number
  cpu: number
  workers: number
  opsPerSec: number
  elapsedMs: number
  jitterMs: number
  peakMib: number
}
export interface Comparison {
  at: number
  cpuLimit: number
  baseline: ResultRow
  scheduled: ResultRow
  backend: string
}
export interface Cost {
  privateMib: number
  cpu: number
  instances: number
  incomplete: boolean
}
export interface Snapshot {
  background: boolean
  compactTray: boolean
  historyEpoch: number
  historyAnchor: number | null
  historyStart: number | null
  overhead: null | { current: Cost; lastTray: Cost | null }
  audit: {
    live: {
      status: 'off' | 'starting' | 'on' | 'stopping' | 'error'
      files: boolean
      registry: boolean
      dropped: number
      error: string | null
      usage?: Cost | null
    }
    count: number
    skipped: number
    pending: number
    revision: number
    warning: string | null
  }
  platform: PlatformInfo
  settings: Settings
  effective: Profile
  reason: string
  activity: { foreground: string | null; idleSecs: number | null; fullscreen: boolean }
  ready: boolean
  reading: Reading
  sampleMs: number
  rows: Proc[]
  history: Reading[]
  plan: Plan
  clients: string[]
  warning: string | null
  benchmark: {
    active: boolean
    first: ResultRow | null
    limit: number
    elapsedMs: number
    last: Comparison | null
    error: string | null
  }
}

export type Request =
  | { type: 'poll'; after: number; epoch: number }
  | { type: 'compactTray'; enabled: boolean }
  | { type: 'guardian'; enabled: boolean }
  | { type: 'releaseAll' }
  | { type: 'endSelected'; targets: { pid: number; birth: string }[] }
  | {
      type: 'external'
      pid: number
      birth: string
      operation:
        | { action: 'limit'; cpu: number }
        | { action: 'resident'; mib: number }
        | { action: 'restoreSoft'; change: number }
        | { action: 'stop' | 'release' | 'releaseResident' }
    }
  | { type: 'artifacts' }
  | { type: 'projectFiles'; project: string | null; before?: number }
  | { type: 'accounts' | 'findMoves'; before?: number }
  | { type: 'recovery'; before?: number }
  | { type: 'earlierArtifacts'; before: number }
  | { type: 'capture'; enabled: boolean }
  | { type: 'decide'; ids: number[]; action: Decision }
  | {
      type: 'snapshot' | 'cancelBenchmark' | 'clearHistory'
    }
  | { type: 'mode'; mode: Mode }
  | { type: 'settings'; settings: Settings }
  | { type: 'startBenchmark'; cpu: number }

export type Change = (request: Request, success?: string) => Promise<boolean>
export type Decision = 'keep' | 'reopen' | 'hold' | 'restore' | 'purge' | 'forget' | 'acknowledgeMove'
export interface Artifact {
  shared: boolean
  uses: { project: string; agent: string; at: number; source: string; session: string }[]
  needsReview: boolean
  movedFrom: string | null
  manifest?: { id: number; members: number }
  id: number
  path: string
  location: string
  title: string
  kind: 'file' | 'tool' | 'cache' | 'archive' | 'app' | 'registry' | 'package'
  agent: string
  at: number
  pid: number | null
  rootPid: number | null
  chain: string
  project: string | null
  basis: 'session' | 'unknown'
  origin: 'kernelFile' | 'kernelKey' | 'codexPatch' | 'claudeWrite'
  context: {
    sessionId: string | null
    sessionVerified: boolean
    workspace: string | null
    workspaceRoots: string[]
    executionDir: string | null
    executionProject: string | null
    conflict: boolean
  }
  length: number
  allocation: number
  protected: boolean
  state: 'new' | 'kept' | 'held'
  registry: boolean
  partial: boolean
  relative: boolean
}
export interface Inventory {
  nextBefore?: number | null
  items: Artifact[]
  excluded: number
  revision: number
}
export interface PageProps {
  data: Snapshot
  change: Change
  t: T
}
export interface Notice {
  text: string
  error: boolean
}
export interface ConfirmAction {
  title: string
  body: string
  button: string
  request: Request
}
