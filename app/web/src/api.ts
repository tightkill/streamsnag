import type {
  AdvancedOptions,
  FsListing,
  PlayTrack,
  ProbeSegmentsResponse,
  ResolvedProxy,
  Settings,
  SystemInfo,
  Health,
  EngineStatusResponse,
  InspectResponse,
  JobKind,
  JobView,
  KernelList,
  OnboardingStatus,
  ProbeResponse,
  ReleaseInfo,
  SaveDirStatus,
  TrackerStatusResponse,
} from './types'

export class ApiError extends Error {
  code: string
  constructor(message: string, code = 'error') {
    super(message)
    this.code = code
  }
}

async function req<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, {
    headers: { 'Content-Type': 'application/json', ...(init?.headers || {}) },
    ...init,
  })
  const text = await res.text()
  const data = text ? JSON.parse(text) : {}
  if (!res.ok) {
    const err = data?.error
    throw new ApiError(err?.message || res.statusText, err?.code || 'http_error')
  }
  return data as T
}

export interface CreateJobInput {
  kind: JobKind
  url: string
  probeId?: string
  saveDir: string
  saveName?: string
  headers?: string[]
  /** 识别阶段解析出的最终下载地址（HTTP 重定向后） */
  finalUrl?: string
  /** 目标文件已存在时覆盖（默认自动改名） */
  overwrite?: boolean
  /** 本地 .torrent 内容（base64）；kind=magnet 时优先于 url */
  torrentBase64?: string
  torrentName?: string
  video?: string[]
  audio?: string[]
  subtitle?: string[]
  threads?: number
  maxSpeed?: string
  muxToMp4?: boolean
  delAfterDone?: boolean
  /** rule（跟随规则）| system | direct | 代理地址 */
  proxy?: string
  /** Phase 1 高级参数（任务级覆盖） */
  advanced?: AdvancedOptions
}

/** 浏览器/WebView 文件转 base64（用于 .torrent 与 aria2c 导入） */
export function fileToBase64(file: File): Promise<string> {
  return file.arrayBuffer().then((buffer) => {
    const bytes = new Uint8Array(buffer)
    const chunk = 0x8000
    let binary = ''
    for (let i = 0; i < bytes.length; i += chunk) {
      const part = bytes.subarray(i, i + chunk)
      let s = ''
      for (let j = 0; j < part.length; j++) s += String.fromCharCode(part[j])
      binary += s
    }
    return btoa(binary)
  })
}

export const api = {
  health: () => req<Health>('/api/health'),

  engines: () => req<EngineStatusResponse>('/api/engines'),

  installAria2Brew: () =>
    req<{
      ok: boolean
      alreadyInstalled?: boolean
      path?: string
      version?: string | null
      logTail?: string
    }>('/api/engines/aria2/brew', { method: 'POST' }),

  importAria2: (fileName: string, contentBase64: string) =>
    req<{ ok: boolean; path: string; version?: string | null }>('/api/engines/aria2/import', {
      method: 'POST',
      body: JSON.stringify({ fileName, contentBase64 }),
    }),

  inspect: (url: string, headers: string[], proxy?: string) =>
    req<InspectResponse>('/api/inspect', {
      method: 'POST',
      body: JSON.stringify({ url, headers, proxy }),
    }),

  inspectTorrent: (fileName: string, contentBase64: string) =>
    req<InspectResponse>('/api/torrents/inspect', {
      method: 'POST',
      body: JSON.stringify({ fileName, contentBase64 }),
    }),

  probe: (
    url: string,
    headers: string[],
    saveName?: string,
    proxy?: string,
    /** 拖拽本地播放列表：内容直接交给 daemon 落盘后用本地文件路径解析 */
    local?: { name: string; content: string },
  ) =>
    req<ProbeResponse>('/api/probe', {
      method: 'POST',
      body: JSON.stringify({
        url,
        headers,
        saveName,
        proxy,
        ...(local ? { localContent: local.content, localName: local.name } : {}),
      }),
    }),

  listJobs: () => req<{ jobs: JobView[] }>('/api/jobs'),

  probeSegments: (probeId: string, streamId: string) =>
    req<ProbeSegmentsResponse>(
      `/api/probes/${encodeURIComponent(probeId)}/segments?stream=${encodeURIComponent(streamId)}`,
    ),

  createPlay: (input: {
    probeId: string
    video: string[]
    audio: string[]
    subtitle: string[]
    proxy?: string
  }) =>
    req<{ playId: string; url: string; tracks?: PlayTrack[] }>('/api/play', {
      method: 'POST',
      body: JSON.stringify(input),
    }),

  createJobPlay: (id: string) =>
    req<{ jobId: string; url: string; tracks?: PlayTrack[]; live: boolean }>(
      `/api/jobs/${encodeURIComponent(id)}/play`,
      { method: 'POST' },
    ),

  createJob: (input: CreateJobInput) =>
    req<{ jobId: string; saveName: string }>('/api/jobs', {
      method: 'POST',
      body: JSON.stringify(input),
    }),

  cancelJob: (id: string) => req<{ ok: boolean }>(`/api/jobs/${id}/cancel`, { method: 'POST' }),
  resumeJob: (id: string, muxFormat?: string) =>
    req<{ ok: boolean; queued: number }>(`/api/jobs/${id}/resume`, {
      method: 'POST',
      body: JSON.stringify(muxFormat ? { muxFormat } : {}),
    }),
  deleteJob: (id: string) => req<{ ok: boolean }>(`/api/jobs/${id}`, { method: 'DELETE' }),

  fs: (path?: string) =>
    req<FsListing>(`/api/fs${path ? `?path=${encodeURIComponent(path)}` : ''}`),

  settings: () => req<{ settings: Settings }>('/api/settings'),
  trackersStatus: () => req<TrackerStatusResponse>('/api/trackers'),
  refreshTrackers: () =>
    req<{ ok: boolean; status: TrackerStatusResponse }>('/api/trackers/refresh', {
      method: 'POST',
    }),
  onboarding: () => req<OnboardingStatus>('/api/onboarding'),
  setOnboarding: (action: 'complete' | 'skip' | 'reset') =>
    req<{ ok: boolean; dismissed: boolean }>('/api/onboarding', {
      method: 'POST',
      body: JSON.stringify({ action }),
    }),
  prepareSaveDir: (path?: string) =>
    req<{ ok: boolean; saveDir: SaveDirStatus }>('/api/onboarding/prepare-dir', {
      method: 'POST',
      body: JSON.stringify({ path }),
    }),
  saveSettings: (input: Settings) =>
    req<{ ok: boolean; settings: Settings }>('/api/settings', {
      method: 'PUT',
      body: JSON.stringify(input),
    }),
  system: () => req<SystemInfo>('/api/system'),
  cleanTmp: () =>
    req<{
      ok: boolean
      removedJobs: number
      probesRemoved: number
      skippedActive: number
      /** 因解析中或被运行中任务占用而跳过的 probe 目录 */
      skippedProbes?: number
      freedBytes: number
    }>('/api/system/clean-tmp', { method: 'POST' }),
  ffmpegSources: () =>
    req<{ sources: import('./types').FfmpegSource[]; current: import('./types').FfmpegOptions }>(
      '/api/system/ffmpeg/sources',
    ),
  installFfmpeg: (source?: string, url?: string) =>
    req<{
      ok: boolean
      path: string
      arch?: string | null
      version?: string | null
      sizeBytes: number
      source?: string
      proxy?: string
      replaced: boolean
    }>('/api/system/ffmpeg/install', {
      method: 'POST',
      body: JSON.stringify({ source, url }),
    }),
  clearJobLogs: (id: string) =>
    req<{ ok: boolean; linesCleared: number }>(`/api/jobs/${id}/logs/clear`, { method: 'POST' }),
  cleanLogs: () =>
    req<{ ok: boolean; jobs: number; linesCleared: number }>('/api/system/clean-logs', {
      method: 'POST',
    }),
  revealJob: (id: string) => req<{ ok: boolean }>(`/api/jobs/${id}/reveal`, { method: 'POST' }),
  reveal: (path: string) =>
    req<{ ok: boolean }>('/api/system/reveal', {
      method: 'POST',
      body: JSON.stringify({ path }),
    }),

  resolveProxy: (url: string) =>
    req<ResolvedProxy>(`/api/proxy/resolve?url=${encodeURIComponent(url)}`),

  kernels: () => req<KernelList>('/api/kernels'),
  checkKernel: () =>
    req<{ release?: ReleaseInfo | null; current?: string | null; updateAvailable: boolean }>(
      '/api/kernels/check',
      { method: 'POST' },
    ),
  /** 不传 release 时由 daemon 自动检查并安装最新版 */
  installKernel: (release?: ReleaseInfo) =>
    req<{ ok: boolean; version: string }>('/api/kernels/install', {
      method: 'POST',
      body: JSON.stringify(release ? { release } : {}),
    }),
  activateKernel: (version: string) =>
    req<{ ok: boolean; version?: string }>('/api/kernels/activate', {
      method: 'POST',
      body: JSON.stringify({ version }),
    }),
}

export function humanBytes(n: number): string {
  if (!n || n < 0) return '0B'
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  let v = n
  let i = 0
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024
    i++
  }
  return `${i === 0 ? v.toFixed(0) : v.toFixed(2)}${units[i]}`
}

export function humanEta(sec?: number | null): string {
  if (sec == null || !Number.isFinite(sec) || sec <= 0) return '--'
  const h = Math.floor(sec / 3600)
  const m = Math.floor((sec % 3600) / 60)
  const s = Math.floor(sec % 60)
  if (h > 0) return `${h}小时${m}分`
  if (m > 0) return `${m}分${s}秒`
  return `${s}秒`
}
