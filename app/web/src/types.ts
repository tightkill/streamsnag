export type MediaType = 'video' | 'audio' | 'subtitle'

export interface StreamDto {
  id: string
  mediaType: MediaType
  groupId?: string | null
  resolution?: string | null
  bandwidth?: number | null
  codecs?: string | null
  frameRate?: number | null
  language?: string | null
  name?: string | null
  channels?: string | null
  role?: string | null
  url: string
  segmentsCount?: number | null
  totalDuration?: number | null
  isLive?: boolean | null
  encrypted?: boolean | null
  selector: string
}

export interface SegmentDto {
  index: number
  duration?: number | null
  bytes?: number | null
  url: string
  encrypted: boolean
  encryption?: string | null
  byteRange?: string | null
}

export interface PlayTrack {
  id: string
  kind: 'video' | 'audio' | 'subtitle'
  url: string
}

export interface ProbeSegmentsResponse {
  probeId: string
  streamId: string
  segments: SegmentDto[]
}

export interface ProxySettings {
  mode: 'system' | 'direct' | 'custom'
  url: string
}

export interface ProxyRule {
  match: string
  proxy: string
}

export interface Limits {
  /** 目标 fd 软上限，0 = 不干预 */
  nofile: number
}

export interface MergeOptions {
  /** ffmpeg 用 concat 清单逐段读；默认 false（本机虚拟输入） */
  useDemuxer: boolean
  /** 纯二进制拼接，不调 ffmpeg */
  binaryMerge: boolean
  /** 混流目标格式：mp4 | mkv | none */
  muxFormat: 'mp4' | 'mkv' | 'none'
}

export interface FfmpegCandidate {
  path: string
  arch?: string | null
  exists: boolean
  /** 架构与本机一致，不需要 Rosetta */
  native: boolean
  /** 实际使用的那一个 */
  chosen: boolean
}

export interface FfmpegSource {
  id: string
  label: string
  base: string
}

export interface FfmpegOptions {
  /** auto | official | tsinghua | aliyun | tencent | ustc | huawei | custom */
  source: string
  customUrl: string
}

export interface FfmpegInfo {
  path?: string | null
  arch?: string | null
  /** true = 架构不匹配，在 Apple Silicon 上走 Rosetta */
  needsRosetta: boolean
  version?: string | null
}

export interface JobOptions {
  /** 同时下载的任务数上限，超出排队 */
  maxConcurrent: number
  /** 每个任务的下载线程数 */
  threads: number
  /** daemon 启动时自动继续未完成任务 */
  autoResume: boolean
}

export interface StorageOptions {
  /** 默认保存目录，空字符串表示用 ~/Movies */
  defaultSaveDir: string
  /** 最近下载使用的目录（最新在前），由 daemon 在创建任务时维护 */
  recentSaveDirs?: string[]
  /** 任务成功后自动删除临时分片 */
  cleanTmpOnDone: boolean
}

export interface OnboardingSettings {
  completed: boolean
  skippedAt?: number | null
  completedAt?: number | null
}

/** 应用自动更新偏好，由 daemon 代为持久化；老版本 settings.json 可能没有 */
export interface UpdaterOptions {
  /** 启动时静默检查新版本（默认开） */
  autoCheck: boolean
}

export interface MuxImport {
  path: string
  lang: string
  name: string
}

/** N_m3u8DL-RE 高级参数（Phase 1 + Phase 2：直播录制 / 混流扩展） */
export interface AdvancedOptions {
  downloadRetryCount: number
  httpRequestTimeout: number
  checkSegmentsCount: boolean
  appendUrlParams: boolean
  concurrentDownload: boolean
  savePattern: string
  customRange: string
  noDateInfo: boolean
  maxSpeed: string
  subFormat: 'SRT' | 'VTT' | string
  autoSubtitleFix: boolean
  subOnly: boolean
  keys: string[]
  keyTextFile: string
  decryptionEngine: string
  decryptionBinaryPath: string
  mp4RealTimeDecryption: boolean
  selectVideo: string
  selectAudio: string
  selectSubtitle: string
  adKeyword: string
  // Phase 2：直播录制
  livePerformAsVod: boolean
  liveRealTimeMerge: boolean
  liveKeepSegments: boolean
  livePipeMux: boolean
  liveFixVttByAudio: boolean
  liveRecordLimit: string
  liveWaitTime: number
  liveTakeCount: number
  // Phase 2：混流扩展与外部媒体
  muxer: string
  muxerBinPath: string
  muxSkipSub: boolean
  muxKeep: boolean
  muxImports: MuxImport[]
}

export interface Settings {
  proxy: ProxySettings
  rules: ProxyRule[]
  limits: Limits
  merge: MergeOptions
  jobs: JobOptions
  storage: StorageOptions
  ffmpeg: FfmpegOptions
  /** 老版本 settings.json 可能没有这个字段 */
  onboarding?: OnboardingSettings
  /** 老版本 settings.json 可能没有这个字段 */
  updater?: UpdaterOptions
  /** 老版本 settings.json 可能没有这个字段 */
  advanced?: AdvancedOptions
}

export interface SaveDirStatus {
  path: string
  exists: boolean
  writable: boolean
  ready: boolean
}

export interface OnboardingStatus {
  completed: boolean
  skippedAt?: number | null
  completedAt?: number | null
  dismissed: boolean
  ready: boolean
  steps: {
    kernel: { ready: boolean; path?: string | null; version?: string | null }
    ffmpeg: {
      ready: boolean
      path?: string | null
      arch?: string | null
      version?: string | null
      needsRosetta: boolean
      native: boolean
    }
    saveDir: SaveDirStatus
  }
}

export interface FdLimit {
  soft: number
  hard: number
}

export interface SystemInfo {
  ffmpeg: FfmpegInfo
  /** 所有候选及其架构，用于解释为什么用了这一个 */
  ffmpegCandidates?: FfmpegCandidate[]
  hostArch?: string
  dataDir: string
  jobsDir: string
  probesDir: string
  fdLimit: FdLimit
  usage: { jobsBytes: number; probesBytes: number }
  jobs: { jobId: string; state: string; tmpDir: string; bytes: number }[]
}

export interface ResolvedProxy {
  url: string
  host?: string | null
  choice: { kind: string; url?: string }
  label: string
  matchedRule?: string | null
}

export interface ProbeResponse {
  probeId: string
  url: string
  saveName: string
  workDir: string
  isLive: boolean
  totalStreams: number
  streams: StreamDto[]
  proxy: string
  proxyRule?: string | null
  /** 本次解析时一次性使用的代理覆盖值（rule/direct/system/具体地址） */
  proxyOverride?: string | null
}

export type JobState =
  | 'queued'
  | 'preparing'
  | 'downloading'
  | 'merging'
  | 'muxing'
  | 'done'
  | 'failed'
  | 'canceling'
  | 'canceled'
  | 'interrupted'

export interface LogLine {
  at: number
  level: string
  text: string
}

export interface JobView {
  id: string
  url: string
  saveName: string
  saveDir: string
  workDir: string
  state: JobState
  createdAt: number
  finishedAt?: number | null
  exitCode?: number | null
  error?: string | null
  bytes: number
  totalBytes: number
  speed: number
  eta?: number | null
  percent: number
  outputs: string[]
  proxy: string
  /** 排队位置（1 起，仅 queued 有值） */
  queuePosition?: number | null
  /** 本任务的下载线程数 */
  threads: number
  canResume: boolean
  /** 直播录制任务（无固定总量） */
  isLive: boolean
  logs: LogLine[]
}

export interface Health {
  ok: boolean
  ffmpeg?: FfmpegInfo
  version: string
  uptimeSecs: number
  rid: string
  kernel: { path?: string | null; version?: string | null }
  /** 前端资源指纹：壳用它判断是否需要重启 daemon 以加载新前端 */
  assetHash?: string | null
}

export interface KernelRow {
  version: string
  path: string
  size: number
  installedAt?: string | null
}

export interface ReleaseInfo {
  tag: string
  assetName: string
  url: string
  size: number
  digest?: string | null
  publishedAt: string
  rid: string
}

export interface KernelList {
  rid: string
  repo?: string
  current?: string | null
  active: { path?: string | null; version?: string | null }
  installed: KernelRow[]
  kernelsDir: string
}

export interface FsListing {
  path: string
  parent?: string | null
  home: string
  dirs: { name: string; path: string }[]
}

export type ServerEvent =
  | { type: 'hello'; serverTime: number; kernel: { version?: string | null } }
  | { type: 'job.state'; jobId: string; state: JobState }
  | {
      type: 'job.progress'
      jobId: string
      state: JobState
      bytes: number
      totalBytes: number
      speed: number
      eta?: number | null
      percent: number
      human: { bytes: string; total: string; speed: string }
    }
  | { type: 'job.log'; jobId: string; level: string; text: string }
  | { type: 'job.done'; jobId: string; state: JobState; exitCode: number; outputs: string[] }
  | { type: 'kernel.install'; stage: string; version?: string; message?: string }
  | {
      type: 'transfer'
      /** ffmpeg | kernel */
      scope: 'ffmpeg' | 'kernel'
      /** resolving | downloading | verifying | extracting | done | failed */
      stage: string
      bytes?: number
      totalBytes?: number
      percent?: number
      speed?: number
      message?: string
    }
  | { type: 'queue'; queued: number; active: number; at: number }
  | { type: 'logs.cleared'; jobId?: string }
  | { type: 'warn'; message: string }
