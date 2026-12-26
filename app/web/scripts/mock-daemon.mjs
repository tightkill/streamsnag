/**
 * 开发/自查用 mock daemon：零依赖，纯 node http。
 * 用法：node mock-daemon.mjs --port 5191 --mode tasks --port 5192 --mode empty ...
 * mode: tasks | empty | onboarding
 */
import http from 'node:http'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const here = path.dirname(fileURLToPath(import.meta.url))
const dist = path.resolve(here, '../dist')

const args = process.argv.slice(2)
const pairs = []
for (let i = 0; i < args.length; i += 2) {
  if (args[i] === '--port') pairs.push({ port: Number(args[i + 1]), mode: args[i + 3] })
}

const SETTINGS = {
  proxy: { mode: 'system', url: '' },
  rules: [
    { match: 'youtube.com', proxy: 'http://127.0.0.1:7890' },
    { match: '*.googlevideo.com', proxy: 'http://127.0.0.1:7890' },
  ],
  limits: { nofile: 0 },
  merge: { useDemuxer: false, binaryMerge: false, muxFormat: 'mp4' },
  jobs: { maxConcurrent: 3, threads: 8, autoResume: true },
  storage: {
    defaultSaveDir: '/Users/tk/Movies',
    recentSaveDirs: ['/Users/tk/Movies', '/Users/tk/Downloads', '/Volumes/SSD/番剧'],
    cleanTmpOnDone: true,
  },
  ffmpeg: { source: 'auto', customUrl: '' },
  onboarding: { completed: true },
  advanced: {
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
  },
}

const HEALTH = {
  ok: true,
  version: '0.3.1',
  uptimeSecs: 4210,
  rid: 'darwin-arm64',
  assetHash: 'a1b2c3d4e5f60718',
  kernel: { version: 'v2.7.0+build.1', path: '/kernels/v2.7.0/N_m3u8DL-RE' },
  ffmpeg: { path: '/opt/homebrew/bin/ffmpeg', arch: 'arm64', needsRosetta: false, version: 'ffmpeg version 7.1.1' },
}

const STREAMS = [
  { id: 'v0', mediaType: 'video', resolution: '1920x1080', bandwidth: 5324000, codecs: 'avc1.640028', frameRate: 30, role: '1080p 高码率', url: 'v', segmentsCount: 312, totalDuration: 2496, isLive: false, encrypted: false, selector: 'b:5324000' },
  { id: 'v1', mediaType: 'video', resolution: '1280x720', bandwidth: 2410000, codecs: 'avc1.64001f', frameRate: 30, role: '720p 标准', url: 'v', segmentsCount: 312, totalDuration: 2496, isLive: false, encrypted: false, selector: 'b:2410000' },
  { id: 'v2', mediaType: 'video', resolution: '854x480', bandwidth: 964000, codecs: 'avc1.64001e', frameRate: 30, role: '480p 流畅', url: 'v', segmentsCount: 312, totalDuration: 2496, isLive: false, encrypted: false, selector: 'b:964000' },
  { id: 'a0', mediaType: 'audio', language: 'zh', name: '中文', channels: '2', codecs: 'mp4a.40.2', bandwidth: 128000, url: 'a', segmentsCount: 312, totalDuration: 2496, isLive: false, encrypted: false, selector: 'a:zh' },
  { id: 'a1', mediaType: 'audio', language: 'en', name: 'English', channels: '2', codecs: 'mp4a.40.2', bandwidth: 128000, url: 'a', segmentsCount: 312, totalDuration: 2496, isLive: false, encrypted: false, selector: 'a:en' },
  { id: 's0', mediaType: 'subtitle', language: 'zh', name: '简体中文', groupId: 'sub', url: 's', segmentsCount: 312, totalDuration: 2496, isLive: false, encrypted: false, selector: 's:zh' },
  { id: 's1', mediaType: 'subtitle', language: 'en', name: 'English', groupId: 'sub', url: 's', segmentsCount: 312, totalDuration: 2496, isLive: false, encrypted: false, selector: 's:en' },
]

const SEGMENTS = Array.from({ length: 12 }, (_, i) => ({
  index: i,
  duration: 8,
  bytes: i === 3 ? null : 1_842_816,
  url: `https://cdn.demo.example.com/vod/1080p/seg-${String(i).padStart(4, '0')}.m4s?token=mock`,
  encrypted: i % 4 === 3,
  encryption: i % 4 === 3 ? 'AES-128' : null,
  byteRange: null,
}))

const PROBE = {
  probeId: 'mock-probe-1',
  url: 'https://demo.example.com/video/master.m3u8',
  saveName: '深夜纪录短片',
  workDir: '/tmp/mock',
  isLive: false,
  totalStreams: STREAMS.length,
  streams: STREAMS,
  proxy: 'http://127.0.0.1:7890',
  proxyRule: 'youtube.com',
  proxyOverride: null,
}

function job(partial) {
  return {
    id: 'j-' + Math.random().toString(36).slice(2, 8),
    url: 'https://demo.example.com/video/master.m3u8',
    saveDir: '/Users/tk/Movies',
    workDir: '/tmp/mock',
    createdAt: Date.now() - 3600_000,
    finishedAt: null,
    exitCode: null,
    error: null,
    bytes: 0,
    totalBytes: 0,
    speed: 0,
    eta: null,
    percent: 0,
    outputs: [],
    proxy: 'http://127.0.0.1:7890',
    queuePosition: null,
    threads: 8,
    canResume: false,
    isLive: false,
    logs: [],
    ...partial,
  }
}

const JOBS = [
  job({
    saveName: '第05集 激流勇进.mp4',
    state: 'downloading',
    percent: 62.4,
    bytes: 1_497_600_000,
    totalBytes: 2_400_000_000,
    speed: 3_355_443,
    eta: 270,
    logs: [
      { at: Date.now(), level: 'INFO', text: '已解析 7 条轨道，开始下载' },
      { at: Date.now(), level: 'INFO', text: '视频：1080p 高码率（5324 Kbps）' },
      { at: Date.now(), level: 'WARN', text: '分片 118 下载超时，正在重试（2/5）' },
    ],
  }),
  job({ saveName: '第06集 暗流涌动.mp4', state: 'queued', queuePosition: 1 }),
  job({
    saveName: '城市天际线.mp4',
    state: 'done',
    percent: 100,
    bytes: 986_112_000,
    totalBytes: 986_112_000,
    finishedAt: Date.now() - 600_000,
    outputs: ['/Users/tk/Movies/城市天际线.mp4'],
  }),
  job({
    saveName: '演唱会直拍.mkv',
    state: 'failed',
    percent: 41.2,
    bytes: 320_000_000,
    totalBytes: 777_000_000,
    canResume: true,
    error: 'HTTP 403 Forbidden：站点拦截了直链，试试浏览器 UA 或填写 Cookie / Referer',
    logs: [{ at: Date.now(), level: 'ERROR', text: 'HTTP 403 Forbidden' }],
  }),
  job({
    saveName: '周末vlog.mp4',
    state: 'interrupted',
    percent: 30.0,
    bytes: 180_000_000,
    totalBytes: 600_000_000,
    canResume: true,
  }),
  job({
    saveName: '体育频道直播.ts',
    state: 'downloading',
    isLive: true,
    percent: 0,
    bytes: 486_539_264,
    totalBytes: 0,
    speed: 2_516_582,
    logs: [{ at: Date.now(), level: 'INFO', text: '直播录制中…' }],
  }),
]

const SYSTEM = {
  ffmpeg: HEALTH.ffmpeg,
  ffmpegCandidates: [
    { path: '/Users/tk/Library/Application Support/StreamSnag/bin/ffmpeg', arch: 'arm64', exists: true, native: true, chosen: true },
    { path: '/usr/local/bin/ffmpeg', arch: 'x86_64', exists: true, native: false, chosen: false },
  ],
  hostArch: 'arm64',
  dataDir: '/Users/tk/Library/Application Support/StreamSnag',
  jobsDir: '/Users/tk/Library/Application Support/StreamSnag/jobs',
  probesDir: '/Users/tk/Library/Application Support/StreamSnag/probes',
  fdLimit: { soft: 2560, hard: 10240 },
  usage: { jobsBytes: 512 * 1024 * 1024, probesBytes: 8 * 1024 * 1024 },
  jobs: [],
}

const KERNELS = {
  rid: 'osx-arm64',
  repo: 'https://github.com/nilaoda/N_m3u8DL-RE',
  current: 'v2.7.0',
  active: { version: 'v2.7.0', path: '/kernels/v2.7.0/N_m3u8DL-RE' },
  installed: [
    { version: 'v2.7.0', path: '/kernels/v2.7.0/N_m3u8DL-RE', size: 24_117_248 },
    { version: 'v2.6.2', path: '/kernels/v2.6.2/N_m3u8DL-RE', size: 23_890_432 },
  ],
  kernelsDir: '/Users/tk/Library/Application Support/StreamSnag/kernels',
}

const FF_SOURCES = {
  sources: [
    { id: 'auto', label: '自动（优先国内镜像）', base: '' },
    { id: 'tsinghua', label: '清华 TUNA 镜像', base: 'https://mirrors.tuna.tsinghua.edu.cn' },
    { id: 'official', label: '官方源', base: 'https://evermeet.cx' },
  ],
  current: { source: 'auto', customUrl: '' },
}

const FS_LISTING = {
  path: '/Users/tk/Movies',
  parent: '/Users/tk',
  home: '/Users/tk',
  dirs: [
    { name: '电影', path: '/Users/tk/Movies/电影' },
    { name: '剧集', path: '/Users/tk/Movies/剧集' },
    { name: ' recordings', path: '/Users/tk/Movies/recordings' },
    { name: '下载缓存', path: '/Users/tk/Movies/下载缓存' },
  ],
}

function onboardingFor(mode) {
  if (mode === 'onboarding') {
    return {
      completed: false,
      dismissed: false,
      ready: false,
      steps: {
        kernel: { ready: false, path: null, version: null },
        ffmpeg: { ready: false, path: null, arch: null, version: null, needsRosetta: false, native: false },
        saveDir: { path: '/Users/tk/Movies', exists: false, writable: false, ready: false },
      },
    }
  }
  return {
    completed: true,
    dismissed: true,
    completedAt: Date.now() - 86400_000,
    ready: true,
    steps: {
      kernel: { ready: true, version: 'v2.7.0+build.1' },
      ffmpeg: { ready: true, path: '/opt/homebrew/bin/ffmpeg', arch: 'arm64', needsRosetta: false, native: true },
      saveDir: { path: '/Users/tk/Movies', exists: true, writable: true, ready: true },
    },
  }
}

function apiFor(mode, url, method) {
  const jobs = mode === 'empty' ? [] : JOBS
  if (url === '/api/health') return HEALTH
  if (url === '/api/settings') {
    if (method === 'PUT') return { ok: true, settings: SETTINGS }
    return { settings: SETTINGS }
  }
  if (url === '/api/jobs') {
    if (method === 'POST') return { jobId: 'j-new', saveName: 'mock.mp4' }
    return { jobs }
  }
  if (url.startsWith('/api/jobs/')) return { ok: true }
  if (url === '/api/probe') return PROBE
  if (url === '/api/play') return { playId: 'mock-play', url: '/api/play/mock-play/index.m3u8' }
  if (url === '/api/probes/mock-probe-1/segments') return { probeId: 'mock-probe-1', streamId: 'v0', segments: SEGMENTS }
  if (url === '/api/onboarding') return onboardingFor(mode)
  if (url.startsWith('/api/onboarding')) return { ok: true, dismissed: true }
  if (url === '/api/system') return SYSTEM
  if (url === '/api/system/ffmpeg/sources') return FF_SOURCES
  if (url.startsWith('/api/system/')) return { ok: true, removedJobs: 2, probesRemoved: 5, skippedActive: 0, skippedProbes: 0, freedBytes: 234_881_024 }
  if (url === '/api/kernels') return KERNELS
  if (url === '/api/kernels/check') {
    return { release: { tag: 'v2.8.0', assetName: 'N_m3u8DL-RE_Beta_osx-arm64_20260101.zip', url: '', size: 24_431_820, digest: 'sha256-xxx', publishedAt: '2026-01-01', rid: 'osx-arm64' }, current: 'v2.7.0', updateAvailable: true }
  }
  if (url.startsWith('/api/kernels/')) return { ok: true, version: 'v2.8.0' }
  if (url === '/api/fs') return FS_LISTING
  if (url.startsWith('/api/proxy/resolve')) {
    return { url: '', host: 'youtube.com', choice: { kind: 'custom', url: 'http://127.0.0.1:7890' }, label: 'http://127.0.0.1:7890', matchedRule: 'youtube.com' }
  }
  return { ok: true }
}

function serve({ port, mode }) {
  const server = http.createServer((req, res) => {
    const u = new URL(req.url, 'http://x')
    if (u.pathname.startsWith('/api/')) {
      res.writeHead(200, { 'Content-Type': 'application/json' })
      res.end(JSON.stringify(apiFor(mode, u.pathname, req.method)))
      return
    }
    const file = u.pathname === '/' ? '/index.html' : u.pathname
    const abs = path.join(dist, file)
    if (fs.existsSync(abs) && fs.statSync(abs).isFile()) {
      const ext = path.extname(abs)
      const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml' }
      res.writeHead(200, { 'Content-Type': types[ext] || 'application/octet-stream' })
      fs.createReadStream(abs).pipe(res)
    } else {
      res.writeHead(200, { 'Content-Type': 'text/html' })
      fs.createReadStream(path.join(dist, 'index.html')).pipe(res)
    }
  })
  return new Promise((ok) => server.listen(port, '127.0.0.1', () => ok(server)))
}

export async function startAll() {
  return Promise.all(pairs.map(serve))
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  await startAll()
  console.log('mock daemons ready')
}
