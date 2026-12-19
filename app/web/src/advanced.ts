import type { AdvancedOptions, MuxImport } from './types'

export const DEFAULT_ADVANCED: AdvancedOptions = {
  downloadRetryCount: 3,
  httpRequestTimeout: 100,
  checkSegmentsCount: true,
  appendUrlParams: false,
  concurrentDownload: false,
  savePattern: '',
  customRange: '',
  noDateInfo: false,
  maxSpeed: '',
  subFormat: 'SRT',
  autoSubtitleFix: true,
  subOnly: false,
  keys: [],
  keyTextFile: '',
  decryptionEngine: '',
  decryptionBinaryPath: '',
  mp4RealTimeDecryption: false,
  selectVideo: '',
  selectAudio: '',
  selectSubtitle: '',
  adKeyword: '',
  livePerformAsVod: false,
  liveRealTimeMerge: false,
  liveKeepSegments: true,
  livePipeMux: false,
  liveFixVttByAudio: false,
  liveRecordLimit: '',
  liveWaitTime: 0,
  liveTakeCount: 16,
  muxer: '',
  muxerBinPath: '',
  muxSkipSub: false,
  muxKeep: false,
  muxImports: [],
}

function normalizeMuxImports(list?: MuxImport[] | null): MuxImport[] {
  if (!Array.isArray(list)) return []
  return list.map((i) => ({
    path: i?.path || '',
    lang: i?.lang || '',
    name: i?.name || '',
  }))
}

/** 补齐旧版本设置里缺失的高级参数字段 */
export function withAdvancedDefaults(a?: Partial<AdvancedOptions> | null): AdvancedOptions {
  const base = { ...DEFAULT_ADVANCED, ...(a || {}) }
  return {
    ...base,
    keys: Array.isArray(base.keys) ? [...base.keys] : [],
    muxImports: normalizeMuxImports(base.muxImports),
  }
}

/** 与基线配置相比被覆盖的字段数 */
export function advancedDiffCount(value: AdvancedOptions, base: AdvancedOptions): number {
  return (Object.keys(DEFAULT_ADVANCED) as (keyof AdvancedOptions)[]).filter(
    (k) => JSON.stringify(value[k]) !== JSON.stringify(base[k]),
  ).length
}
