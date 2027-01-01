import { useEffect, useMemo, useRef, useState } from 'react'
import { api, fileToBase64 } from '../api'
import type { AdvancedOptions, InspectResponse, PlayTrack, ProbeResponse, Settings } from '../types'
import { DirPicker } from '../components/DirPicker'
import { StreamPicker, defaultSelection, type Selection } from '../components/StreamPicker'
import { StreamPlayerModal } from '../components/StreamPlayerModal'
import { openPlayerWindow } from '../player'
import { AdvancedFields } from '../components/AdvancedFields'
import { advancedDiffCount, withAdvancedDefaults } from '../advanced'
import { parseCurl } from '../curl'

interface Props {
  settings?: Settings | null
  onCreated: () => void
  /** 创建任务后立即打开边下边播（由 App 接管播放器弹窗） */
  onPlayCreated?: (jobId: string, title?: string) => void
  toast: (msg: string) => void
  /** Deep link 预填的链接 */
  initialUrl?: string
  /** 拖入的本地播放列表（内容已在 App.tsx 读出） */
  localFile?: { name: string; content: string }
  /** 拖入/选择的本地 .torrent 种子（base64） */
  localTorrent?: { name: string; base64: string }
}



const EMPTY: Selection = { video: [], audio: [], subtitle: [] }

function looksLikeDownloadUrl(s: string): boolean {
  return /^https?:\/\/\S+$/i.test(s) || /^magnet:\?\S+$/i.test(s)
}

/** 多数 CDN 会拒绝非浏览器 UA，403 时点一下就能过 */
function humanSize(n: number): string {
  if (!n || n < 0) return '0 B'
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  let v = n
  let i = 0
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024
    i++
  }
  return `${i === 0 ? v.toFixed(0) : v.toFixed(2)} ${units[i]}`
}

const BROWSER_UA =
  'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15'

export function NewTaskForm({ settings, onCreated, onPlayCreated, toast, initialUrl, localFile, localTorrent }: Props) {
  const [url, setUrl] = useState(initialUrl ?? '')
  const [headersText, setHeadersText] = useState('')
  const [advanced, setAdvanced] = useState(false)
  const [useBrowserUA, setUseBrowserUA] = useState(false)
  const [probing, setProbing] = useState(false)
  const [probe, setProbe] = useState<ProbeResponse | null>(null)
  const [inspected, setInspected] = useState<InspectResponse | null>(null)
  const [torrentFile, setTorrentFile] = useState<{ name: string; base64: string } | null>(
    localTorrent ?? null,
  )
  const torrentInputRef = useRef<HTMLInputElement>(null)
  const [confirmedHtml, setConfirmedHtml] = useState(false)
  const [overwrite, setOverwrite] = useState(false)
  const [connections, setConnections] = useState(settings?.jobs.threads ?? 8)
  const [directMaxSpeed, setDirectMaxSpeed] = useState('')
  const [selection, setSelection] = useState<Selection>(EMPTY)
  const [fileName, setFileName] = useState('')
  const [saveDir, setSaveDir] = useState('')
  const [saveDirTouched, setSaveDirTouched] = useState(false)
  const [dirOpen, setDirOpen] = useState(false)
  const [dirMenuOpen, setDirMenuOpen] = useState(false)
  const dirComboRef = useRef<HTMLDivElement>(null)
  const [proxyMode, setProxyMode] = useState('rule')
  const [probeProxy, setProbeProxy] = useState('rule')
  const [customProxy, setCustomProxy] = useState('')
  const [muxFormat, setMuxFormat] = useState<string>('')
  const [error, setError] = useState('')
  const [starting, setStarting] = useState(false)
  const [playing, setPlaying] = useState<{
    url: string
    title: string
    tracks?: PlayTrack[]
  } | null>(null)
  const [playLoading, setPlayLoading] = useState(false)
  const [advOpts, setAdvOpts] = useState<AdvancedOptions>(() =>
    withAdvancedDefaults(settings?.advanced),
  )
  const [advTouched, setAdvTouched] = useState(false)
  const [advOpen, setAdvOpen] = useState(false)

  const baselineAdvanced = withAdvancedDefaults(settings?.advanced)
  useEffect(() => {
    if (!advTouched) setAdvOpts(withAdvancedDefaults(settings?.advanced))
  }, [settings, advTouched])
  useEffect(() => {
    if (settings) setConnections(settings.jobs.threads)
  }, [settings])

  const patchAdvanced = (p: Partial<AdvancedOptions>) => {
    setAdvTouched(true)
    setAdvOpts((prev) => ({ ...prev, ...p }))
  }
  const resetAdvanced = () => {
    setAdvTouched(false)
    setAdvOpts(baselineAdvanced)
  }
  const advChanged = advancedDiffCount(advOpts, baselineAdvanced)

  const manualHeaders = headersText.split('\n').map((s) => s.trim()).filter(Boolean)
  const headers = useBrowserUA
    ? manualHeaders.some((h) => /^user-agent\s*:/i.test(h))
      ? manualHeaders
      : [`User-Agent: ${BROWSER_UA}`, ...manualHeaders]
    : manualHeaders

  // 解析出口：一次性覆盖，不写回设置
  const effectiveProxy = probeProxy === '__custom' ? customProxy.trim() : probeProxy
  const globalProxyLabel =
    settings?.proxy.mode === 'direct'
      ? '直连'
      : settings?.proxy.mode === 'custom'
        ? settings.proxy.url
        : '系统代理'

  // 默认保存目录：上次下载用过的目录 > 设置里的默认目录 > ~/Movies
  const recentDirs = useMemo(
    () =>
      (settings?.storage.recentSaveDirs ?? [])
        .map((d) => d.trim())
        .filter((d) => d.length > 0),
    [settings],
  )
  useEffect(() => {
    if (saveDirTouched) return
    const last = recentDirs[0]
    if (last) {
      setSaveDir(last)
      return
    }
    const configured = settings?.storage.defaultSaveDir?.trim()
    if (configured) {
      setSaveDir(configured)
      return
    }
    let canceled = false
    api
      .fs()
      .then((l) => {
        if (!canceled) setSaveDir(`${l.home}/Movies`)
      })
      .catch(() => {})
    return () => {
      canceled = true
    }
  }, [settings, recentDirs, saveDirTouched])

  // 最近目录菜单：点外部或按 Esc 收起
  useEffect(() => {
    if (!dirMenuOpen) return
    const onDown = (e: MouseEvent) => {
      if (!dirComboRef.current?.contains(e.target as Node)) setDirMenuOpen(false)
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setDirMenuOpen(false)
    }
    document.addEventListener('mousedown', onDown)
    document.addEventListener('keydown', onKey)
    return () => {
      document.removeEventListener('mousedown', onDown)
      document.removeEventListener('keydown', onKey)
    }
  }, [dirMenuOpen])

  // 拖入的本地播放列表：挂载即解析
  useEffect(() => {
    if (!localFile) return
    void doProbe(undefined, localFile)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  // 拖入的本地种子：挂载即解析
  useEffect(() => {
    if (!localTorrent) return
    void doInspectTorrent(localTorrent.base64, localTorrent.name)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  // 剪贴板预填（只预填，不自动建任务）：WKWebView 可能拒绝 readText（无权限/无手势），
  // 失败时静默，用户可用下面的「从剪贴板粘贴」按钮（点击是合法手势）兜底。
  useEffect(() => {
    if (initialUrl || localFile || url.trim()) return
    void navigator.clipboard
      .readText()
      .then((text) => {
        const t = (text || '').trim()
        if (t && looksLikeDownloadUrl(t)) {
          setUrl((cur) => (cur.trim() ? cur : t))
          toast('已从剪贴板预填链接')
        }
      })
      .catch(() => {})
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  const applyCurl = (raw: string): boolean => {
    const parsed = parseCurl(raw)
    if (!parsed) {
      setError('没有识别到 cURL 命令，请确认复制的是浏览器 Network 里的「Copy as cURL」')
      return false
    }
    setUrl(parsed.url)
    setHeadersText(parsed.headers.join('\n'))
    setUseBrowserUA(false)
    setAdvanced(parsed.headers.length > 0)
    setProbe(null)
    setInspected(null)
    setTorrentFile(null)
    setError('')
    toast(`已导入 cURL：链接 + ${parsed.headers.length} 条请求头`)
    return true
  }

  const pasteFromClipboard = async () => {
    try {
      const t = ((await navigator.clipboard.readText()) || '').trim()
      if (t && looksLikeDownloadUrl(t)) {
        setUrl(t)
      } else {
        toast('剪贴板里没有支持的下载链接')
      }
    } catch {
      toast('无法读取剪贴板，请用 ⌘V 手动粘贴')
    }
  }

  const pasteCurlFromClipboard = async () => {
    try {
      const t = (await navigator.clipboard.readText()) || ''
      if (/^\s*curl(\s|$)/i.test(t)) {
        applyCurl(t)
      } else {
        toast('剪贴板里不是 cURL 命令，请先在 Network 面板右键请求 → Copy as cURL')
      }
    } catch {
      toast('无法读取剪贴板，请直接把 cURL 粘贴到链接输入框')
    }
  }

  const doInspectTorrent = async (base64: string, name?: string) => {
    setProbing(true)
    setError('')
    setProbe(null)
    setInspected(null)
    setConfirmedHtml(false)
    setOverwrite(false)
    try {
      const res = await api.inspectTorrent(name || 'file.torrent', base64)
      setTorrentFile({ name: name || res.url || '种子文件', base64 })
      setInspected(res)
      setSelection(EMPTY)
      setFileName(res.saveName)
      setAdvanced(false)
      setProxyMode('rule')
      setUrl('')
    } catch (e) {
      setError((e as Error).message)
      setTorrentFile(null)
      setInspected(null)
    } finally {
      setProbing(false)
    }
  }

  const pickTorrentFile = async (file: File) => {
    if (file.size > 32 * 1024 * 1024) {
      setError('种子文件过大（上限 32MB）')
      return
    }
    try {
      const base64 = await fileToBase64(file)
      await doInspectTorrent(base64, file.name)
    } catch {
      setError('读取种子文件失败')
    }
  }

  const doProbe = async (overrideHeaders?: string[], local?: { name: string; content: string }) => {
    const target = url.trim()
    if (!local && !target) return
    if (!local && /^\s*curl(\s|$)/i.test(target)) {
      if (!applyCurl(target)) return
      return
    }
    if (probeProxy === '__custom' && !customProxy.trim()) {
      setError('请填写自定义代理地址，例如 http://127.0.0.1:7890')
      return
    }
    setProbing(true)
    setError('')
    setProbe(null)
    setInspected(null)
    setConfirmedHtml(false)
    setOverwrite(false)
    try {
      const inspection = local ? null : await api.inspect(target, overrideHeaders ?? headers, effectiveProxy)
      if (inspection && inspection.kind !== 'stream') {
        setInspected(inspection)
        setSelection(EMPTY)
        setFileName(inspection.saveName)
        setAdvanced(false)
        setProxyMode(effectiveProxy)
        return
      }
      const res = await api.probe(
        local ? '' : target,
        overrideHeaders ?? headers,
        undefined,
        effectiveProxy,
        local,
      )
      setInspected(inspection)
      setProbe(res)
      setSelection(defaultSelection(res.streams))
      setFileName('')
      setAdvanced(false)
      setProxyMode(local ? 'direct' : res.proxyOverride || 'rule')
      setMuxFormat(settings?.merge.muxFormat || 'mp4')
    } catch (e) {
      setError((e as Error).message)
      setProbe(null)
      setInspected(null)
    } finally {
      setProbing(false)
    }
  }

  const startPlay = async () => {
    if (!probe) return
    setPlayLoading(true)
    try {
      const res = await api.createPlay({
        probeId: probe.probeId,
        video: selection.video,
        audio: selection.audio,
        subtitle: selection.subtitle,
        proxy: proxyMode,
      })
      const v = probe.streams.find((s) => selection.video.includes(s.id))
      const title = v?.resolution ? `${probe.saveName} · ${v.resolution}` : probe.saveName
      const opened = await openPlayerWindow({
        url: res.url,
        title,
        tracks: res.tracks,
        source: 'online',
      })
      if (!opened) setPlaying({ url: res.url, title, tracks: res.tracks })
    } catch (e) {
      const msg = (e as Error).message
      toast(msg)
      setError(msg)
    } finally {
      setPlayLoading(false)
    }
  }

  const direct = inspected && inspected.kind !== 'stream' ? inspected : null
  const torrentActive = inspected?.kind === 'torrent' && !!torrentFile
  const resetTorrent = () => {
    setTorrentFile(null)
    setInspected(null)
    setError('')
  }

  const buildJobReq = () => {
    if (probe) {
      const ext = muxFormat === 'mkv' ? 'mkv' : muxFormat === 'mp4' ? 'mp4' : 'ts'
      const typed = fileName.trim()
      const name = typed
        ? /\.[a-z0-9]{2,5}$/i.test(typed)
          ? typed
          : `${typed}.${ext}`
        : probe.saveName
      return {
        kind: 'stream' as const,
        url: probe.url,
        probeId: probe.probeId,
        saveDir,
        saveName: name,
        headers,
        video: selection.video,
        audio: selection.audio,
        subtitle: selection.subtitle,
        proxy: proxyMode,
        advanced: advOpts,
      }
    }
    if (!direct) return null
    if (direct.kind === 'torrent') {
      return {
        kind: 'magnet' as const,
        url: '',
        torrentBase64: torrentFile?.base64 ?? '',
        torrentName: torrentFile?.name,
        saveDir,
        saveName: fileName.trim() || direct.saveName,
        headers: [],
        maxSpeed: directMaxSpeed.trim(),
        proxy: proxyMode,
      }
    }
    return {
      kind: direct.kind,
      url: direct.url,
      finalUrl: direct.kind === 'http' ? direct.finalUrl : undefined,
      saveDir,
      saveName: fileName.trim() || direct.saveName,
      headers: direct.kind === 'http' ? headers : [],
      threads: direct.kind === 'http' ? connections : undefined,
      maxSpeed: directMaxSpeed.trim(),
      overwrite: direct.kind === 'http' ? overwrite : undefined,
      proxy: proxyMode,
    }
  }

  const start = async () => {
    const input = buildJobReq()
    if (!input) return
    setStarting(true)
    setError('')
    try {
      const res = await api.createJob(input)
      toast(`已加入队列：${res.saveName}`)
      setProbe(null)
      setInspected(null)
      setTorrentFile(null)
      setConfirmedHtml(false)
      setOverwrite(false)
      setUrl('')
      onCreated()
    } catch (e) {
      const msg = (e as Error).message
      setError(msg)
      toast(msg)
    } finally {
      setStarting(false)
    }
  }

  const startAndPlay = async () => {
    const input = buildJobReq()
    if (!input) return
    setStarting(true)
    setError('')
    try {
      const res = await api.createJob(input)
      toast(`已加入队列并开始播放：${res.saveName}`)
      if (onPlayCreated) {
        onPlayCreated(res.jobId, res.saveName)
      } else {
        setProbe(null)
        setUrl('')
        onCreated()
      }
    } catch (e) {
      const msg = (e as Error).message
      setError(msg)
      toast(msg)
    } finally {
      setStarting(false)
    }
  }

  const selectedCount =
    selection.video.length + selection.audio.length + selection.subtitle.length
  const playableCount = selection.video.length + selection.audio.length
  const probeOverride = probe?.proxyOverride?.trim() || ''
  // 自定义地址不在固定选项里，补一条，避免下载时又变回全局代理
  const customProbeProxy =
    (probeOverride && !['rule', 'direct', 'system'].includes(probeOverride) ? probeOverride : '') ||
    (direct && !['rule', 'direct', 'system'].includes(effectiveProxy) ? effectiveProxy : '')
  const hasAuth = manualHeaders.some((h) => /^(cookie|referer|authorization)\s*:/i.test(h))
  const isDenied = !!error && /\b(403|401)\b/.test(error)

  return (
    <>
      <section className="composer-card">
        <div className="composer-row">
          <div className="composer-input-wrap">
            <span className="composer-icon" aria-hidden="true">
              <svg width="17" height="17" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5">
                <path d="M6.8 9.2a3 3 0 0 0 4.2 0l1.8-1.8a3 3 0 1 0-4.2-4.2L7.6 4" strokeLinecap="round" />
                <path d="M9.2 6.8a3 3 0 0 0-4.2 0L3.2 8.6a3 3 0 1 0 4.2 4.2l1-1" strokeLinecap="round" />
              </svg>
            </span>
            {localFile ? (
              <input className="composer-input" value={`本地播放列表：${localFile.name}`} disabled />
            ) : torrentActive ? (
              <input
                className="composer-input"
                value={`本地种子：${torrentFile?.name || '种子文件'}`}
                disabled
              />
            ) : (
              <>
                <input
                  className="composer-input"
                  autoFocus
                  placeholder="粘贴 m3u8 / MPD / HTTP / magnet 链接，或浏览器 cURL"
                  value={url}
                  onChange={(e) => {
                    const v = e.target.value
                    if (/^\s*curl(\s|$)/i.test(v)) {
                      applyCurl(v)
                      return
                    }
                    setUrl(v)
                    setTorrentFile(null)
                    setProbe(null)
                    setInspected(null)
                  }}
                  onPaste={(e) => {
                    const text = e.clipboardData.getData('text')
                    if (/^\s*curl(\s|$)/i.test(text)) {
                      e.preventDefault()
                      applyCurl(text)
                    }
                  }}
                  onKeyDown={(e) => e.key === 'Enter' && void doProbe()}
                />
                {url && (
                  <button
                    type="button"
                    className="composer-clear"
                    aria-label="清空输入"
                    title="清空"
                    onClick={() => {
                      setUrl('')
                      setTorrentFile(null)
                      setProbe(null)
                      setInspected(null)
                      setError('')
                    }}
                  >
                    <svg width="10" height="10" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.7">
                      <path d="M2.5 2.5l7 7m0-7-7 7" strokeLinecap="round" />
                    </svg>
                  </button>
                )}
              </>
            )}
          </div>
          {localFile || torrentActive ? (
            <span className="pill composer-pill">
              {probing ? '解析中…' : torrentActive ? '已识别种子' : '已解析'}
            </span>
          ) : (
            <button
              type="button"
              className="btn primary composer-go"
              onClick={() => void doProbe()}
              disabled={probing || !url.trim()}
            >
              {probing ? (
                <>
                  <span className="spinner" aria-hidden="true" />
                  识别中…
                </>
              ) : (
                '识别'
              )}
            </button>
          )}
        </div>

        {!localFile && (
          <div className="composer-tools">
            {!torrentActive && !url.trim() && (
              <button type="button" className="tool-chip" onClick={() => void pasteFromClipboard()}>
                <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5">
                  <rect x="3" y="2.5" width="10" height="11" rx="2" />
                  <path d="M5.5 2.5V2a1 1 0 0 1 1-1h3a1 1 0 0 1 1 1v.5M5.5 6.5h5M5.5 9.5h3.5" strokeLinecap="round" />
                </svg>
                从剪贴板粘贴链接
              </button>
            )}
            {!torrentActive && (
              <button
                type="button"
                className="tool-chip"
                onClick={() => torrentInputRef.current?.click()}
                disabled={probing}
              >
                <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5">
                  <path d="M4 2.5h5l3 3v8a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-10a1 1 0 0 1 1-1Z" strokeLinejoin="round" />
                  <path d="M9 2.5v3h3" strokeLinejoin="round" />
                </svg>
                导入 .torrent 文件
              </button>
            )}
            <input
              ref={torrentInputRef}
              type="file"
              accept=".torrent,application/x-bittorrent"
              style={{ display: 'none' }}
              onChange={(e) => {
                const file = e.target.files?.[0]
                e.target.value = ''
                if (file) void pickTorrentFile(file)
              }}
            />
            {torrentActive && (
              <button type="button" className="tool-chip" onClick={resetTorrent}>
                <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5">
                  <path d="M6.8 9.2a3 3 0 0 0 4.2 0l1.8-1.8a3 3 0 1 0-4.2-4.2L7.6 4" strokeLinecap="round" />
                  <path d="M9.2 6.8a3 3 0 0 0-4.2 0L3.2 8.6a3 3 0 1 0 4.2 4.2l1-1" strokeLinecap="round" />
                </svg>
                换回链接
              </button>
            )}
            {!torrentActive && (
              <>
                <button
                  type="button"
                  className="tool-chip"
                  onClick={() => void pasteCurlFromClipboard()}
                >
                  <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5">
                    <rect x="2" y="3" width="12" height="10" rx="2" />
                    <path d="m5 6.5 2 1.5-2 1.5M8.5 9.8h2.5" strokeLinecap="round" strokeLinejoin="round" />
                  </svg>
                  粘贴浏览器 cURL
                </button>
                <button
                  type="button"
                  className={`tool-chip${advanced ? ' active' : ''}`}
                  onClick={() => setAdvanced((v) => !v)}
                >
                  <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5">
                    <path d="M2.5 4.5h11M2.5 8h11M2.5 11.5h11" strokeLinecap="round" />
                    <circle cx="5.5" cy="4.5" r="1.4" fill="var(--bg-surface)" />
                    <circle cx="10.5" cy="8" r="1.4" fill="var(--bg-surface)" />
                    <circle cx="6.5" cy="11.5" r="1.4" fill="var(--bg-surface)" />
                  </svg>
                  {advanced ? '收起请求头' : '请求头 / Cookie'}
                </button>
              </>
            )}
            {hasAuth && <span className="badge accent">已带鉴权请求头</span>}
            {!hasAuth && manualHeaders.length > 0 && (
              <span className="badge">已填 {manualHeaders.length} 条请求头</span>
            )}
          </div>
        )}

        {!localFile && (
          <div className="composer-proxy">
            <span className="composer-proxy-label">
              <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4">
                <circle cx="8" cy="8" r="5.5" />
                <path d="M2.5 8h11M8 2.5c1.6 1.5 2.4 3.4 2.4 5.5S9.6 12 8 13.5M8 2.5C6.4 4 5.6 5.9 5.6 8s.8 4 2.4 5.5" />
              </svg>
              网络出口
            </span>
            <select value={probeProxy} onChange={(e) => setProbeProxy(e.target.value)}>
              <option value="rule">跟随规则 · {globalProxyLabel}</option>
              <option value="direct">强制直连</option>
              <option value="system">强制系统代理</option>
              <option value="__custom">自定义地址…</option>
            </select>
            {probeProxy === '__custom' && (
              <input
                className="grow"
                placeholder="http://127.0.0.1:7890 或 socks5://127.0.0.1:1080"
                value={customProxy}
                onChange={(e) => setCustomProxy(e.target.value)}
              />
            )}
            <span className="faint small">仅本次识别生效，不修改全局设置</span>
          </div>
        )}

        {advanced && (
          <div className="advanced-box">
            <label className="radio-row">
              <input
                type="checkbox"
                checked={useBrowserUA}
                onChange={(e) => setUseBrowserUA(e.target.checked)}
              />
              <span>
                <strong>使用浏览器 UA</strong>
                <span className="muted small"> · 站点按 UA 拦直链时勾上（会覆盖默认 UA）</span>
              </span>
            </label>
            <textarea
              className="headers-input"
              rows={4}
              placeholder={'每行一条，例如：\nCookie: a=b; c=d\nReferer: https://example.com/watch/123'}
              value={headersText}
              onChange={(e) => setHeadersText(e.target.value)}
            />
            <div className="hint">
              浏览器登录态链接：在开发者工具 Network 面板右键目标请求 →
              <strong> Copy as cURL</strong>，再点上方「粘贴浏览器 cURL」，会自动提取
              Cookie、Referer、User-Agent 等请求头。
            </div>
          </div>
        )}

        {error && <p className="error small probe-error">{error}</p>}
        {direct && direct.engineReady === false && (
          <p className="notice warn small">
            {direct.engineMessage || '该下载类型需要的引擎尚未就绪'}
          </p>
        )}
        {direct?.isHtml && (
          <div className="notice warn small" style={{ marginTop: 12 }}>
            <strong>这看起来是网页（text/html），不一定是文件。</strong>
            <label className="radio-row" style={{ marginTop: 6 }}>
              <input
                type="checkbox"
                checked={confirmedHtml}
                onChange={(e) => setConfirmedHtml(e.target.checked)}
              />
              <span>我确认要把它按文件下载</span>
            </label>
          </div>
        )}
        {isDenied && (
          <div className="error-actions">
            <button
              type="button"
              className="btn small"
              onClick={async () => {
                setUseBrowserUA(true)
                setAdvanced(true)
                await doProbe([`User-Agent: ${BROWSER_UA}`, ...manualHeaders])
              }}
            >
              用浏览器 UA 重试
            </button>
            <button type="button" className="btn small primary" onClick={() => void pasteCurlFromClipboard()}>
              粘贴浏览器 cURL
            </button>
            <button type="button" className="btn small" onClick={() => setAdvanced(true)}>
              手动填写请求头
            </button>
            <span className="faint small">站点常用 UA / Referer / Cookie 拦直链</span>
          </div>
        )}
      </section>

      {(probe || direct) && (
        <>
          {probe && (
          <section className="card">
            <div className="card-head">
              <div>
                <h2>选择轨道</h2>
                <p className="muted small">
                  {probe.totalStreams} 条轨道 · 已选 {selectedCount} ·{' '}
                  {probe.isLive ? '直播' : '点播'}
                </p>
              </div>
              <span className="badge accent">解析成功</span>
            </div>
            <StreamPicker
              key={probe.probeId}
              probeId={probe.probeId}
              streams={probe.streams}
              selection={selection}
              onChange={setSelection}
            />
          </section>
          )}

          <section className="card">
            <h2>输出设置</h2>
            <div className="form-grid">
              <div className={`form-field${probe ? '' : ' full'}`}>
                <label>文件名</label>
                <input
                  placeholder={direct?.saveName || `${probe?.saveName || 'download'}.mp4`}
                  value={fileName}
                  onChange={(e) => setFileName(e.target.value)}
                />
                {direct ? (
                  <div className="hint">
                    {direct.kind === 'torrent'
                      ? `BTIH：${direct.infoHash}；${direct.fileCount ?? 0} 个文件 · ${humanSize(direct.totalBytes ?? 0)}，种子导入后直接开始 BT 下载`
                      : direct.kind === 'magnet'
                        ? `BTIH：${direct.infoHash}；任务名称用于展示，实际文件以种子元数据为准`
                        : `${direct.mime || '普通文件'}${direct.totalBytes ? ` · ${humanSize(direct.totalBytes)}` : ''}${direct.acceptRanges === false ? ' · 不支持分段续传' : ''}`}
                  </div>
                ) : (
                  <div className="hint">
                    可以直接写扩展名决定容器：<code>.mp4</code> / <code>.mkv</code> /{' '}
                    <code>.ts</code>（留空则用 {probe?.saveName}）
                  </div>
                )}
                {direct?.kind === 'torrent' && direct.files && direct.files.length > 0 && (
                  <div className="hint" style={{ wordBreak: 'break-all' }}>
                    包含：
                    {direct.files
                      .slice(0, 5)
                      .map((f) => `${f.path}（${humanSize(f.size)}）`)
                      .join('、')}
                    {direct.filesTruncated || (direct.fileCount ?? 0) > direct.files.length
                      ? ` 等 ${direct.fileCount} 个文件`
                      : ''}
                  </div>
                )}
                {direct?.kind === 'http' && (
                  <label className="radio-row" style={{ marginTop: 2 }}>
                    <input
                      type="checkbox"
                      checked={overwrite}
                      onChange={(e) => setOverwrite(e.target.checked)}
                    />
                    <span>
                      同名文件已存在时覆盖
                      <span className="muted small"> · 默认自动改名为「文件名 (1)」</span>
                    </span>
                  </label>
                )}
              </div>

              {probe && (
                <div className="form-field">
                  <label>混流格式</label>
                  <select value={muxFormat} onChange={(e) => setMuxFormat(e.target.value)}>
                    <option value="mp4">mp4</option>
                    <option value="mkv">mkv（兼容性更好）</option>
                    <option value="none">不混流，只留合并结果</option>
                  </select>
                  <div className="hint">
                    带 <code>timed_id3</code> 之类数据轨的流，mp4 容器会失败，换 mkv 通常能过
                  </div>
                </div>
              )}

              <div className="form-field full">
                <label>保存目录</label>
                <div className="row">
                  <div className="dir-combo" ref={dirComboRef}>
                    <input
                      className="dir-combo-input"
                      placeholder="选择或输入保存目录"
                      value={saveDir}
                      onFocus={() => setDirMenuOpen(false)}
                      onChange={(e) => {
                        setSaveDirTouched(true)
                        setSaveDir(e.target.value)
                      }}
                    />
                    {recentDirs.length > 0 && (
                      <button
                        type="button"
                        className={`dir-combo-toggle${dirMenuOpen ? ' open' : ''}`}
                        aria-label="最近保存目录"
                        aria-expanded={dirMenuOpen}
                        title="最近下载目录"
                        onClick={() => setDirMenuOpen((v) => !v)}
                      >
                        <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.6">
                          <path d="M2.5 4.5 6 8l3.5-3.5" strokeLinecap="round" strokeLinejoin="round" />
                        </svg>
                      </button>
                    )}
                    {dirMenuOpen && (
                      <div className="dir-combo-menu" role="listbox">
                        {recentDirs.map((d) => (
                          <button
                            key={d}
                            type="button"
                            role="option"
                            aria-selected={d === saveDir}
                            className={`dir-combo-item${d === saveDir ? ' active' : ''}`}
                            title={d}
                            onClick={() => {
                              setSaveDirTouched(true)
                              setSaveDir(d)
                              setDirMenuOpen(false)
                            }}
                          >
                            <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.4">
                              <path
                                d="M1.5 3.5A1.5 1.5 0 0 1 3 2h2.6l1.2 1.5H11a1.5 1.5 0 0 1 1.5 1.5v5.5A1.5 1.5 0 0 1 11 12H3a1.5 1.5 0 0 1-1.5-1.5v-7Z"
                                strokeLinejoin="round"
                              />
                            </svg>
                            <span>{d}</span>
                          </button>
                        ))}
                      </div>
                    )}
                  </div>
                  <button
                    className="btn"
                    onClick={() => {
                      setDirMenuOpen(false)
                      setDirOpen(true)
                    }}
                  >
                    选择
                  </button>
                </div>
              </div>

              {direct?.kind === 'http' && (
                <>
                  <div className="form-field">
                    <label>下载连接数</label>
                    <input
                      type="number"
                      min={1}
                      max={16}
                      value={connections}
                      onChange={(e) => setConnections(Math.max(1, Math.min(16, Number(e.target.value) || 1)))}
                    />
                    <div className="hint">服务器不支持 Range 时，aria2 会自动减少分段连接</div>
                  </div>
                  <div className="form-field">
                    <label>下载限速（可选）</label>
                    <input
                      placeholder="例如 5M、500K；留空不限速"
                      value={directMaxSpeed}
                      onChange={(e) => setDirectMaxSpeed(e.target.value)}
                    />
                  </div>
                </>
              )}

              {direct && direct.kind !== 'http' && (
                <div className="form-field">
                  <label>下载限速（可选）</label>
                  <input
                    placeholder="例如 5M、500K；留空不限速"
                    value={directMaxSpeed}
                    onChange={(e) => setDirectMaxSpeed(e.target.value)}
                  />
                </div>
              )}

              <div className="form-field full">
                <label>网络代理</label>
                  <div className="row wrap">
                    <select value={proxyMode} onChange={(e) => setProxyMode(e.target.value)}>
                      <option value="rule">
                        {probeOverride
                          ? '跟随规则（可能与本次识别不同）'
                          : `跟随规则 · ${probe?.proxy || globalProxyLabel}`}
                      </option>
                      <option value="direct">强制直连</option>
                      <option value="system">强制系统代理</option>
                      {customProbeProxy && (
                        <option value={customProbeProxy}>本次识别 · {customProbeProxy}</option>
                      )}
                    </select>
                    <span className="faint small">
                      {direct?.kind === 'magnet' || direct?.kind === 'torrent'
                        ? '代理不保证接管 BT peer 流量；P2P 网络可能暴露本机 IP'
                        : probeOverride
                          ? `本次识别出口 ${probe?.proxy || globalProxyLabel}`
                          : probe?.proxyRule
                            ? `命中规则 ${probe.proxyRule}`
                            : '未命中规则，按全局设置'}
                    </span>
                  </div>
                </div>
            </div>
          </section>

          {probe && (
          <section className="card adv-card">
            <div className="card-head adv-head">
              <div>
                <h2>高级设置</h2>
                <p className="muted small">
                  {probe.isLive
                    ? '检测到直播流：可展开配置直播录制选项（录制时长 / 实时合并 / 管道混流）'
                    : 'N_m3u8DL-RE 下载 / 字幕 / 解密 / 直播 / 混流 / 选流参数，默认使用设置页中的全局配置'}
                </p>
              </div>
              <div className="row">
                {probe.isLive && <span className="badge warn">直播流</span>}
                {advChanged > 0 && <span className="badge accent">已覆盖 {advChanged} 项</span>}
                <button
                  className={`btn ghost small${advOpen ? ' active' : ''}`}
                  onClick={() => setAdvOpen((v) => !v)}
                >
                  {advOpen ? '收起' : '展开'}
                </button>
              </div>
            </div>
            {advOpen && (
              <>
                <AdvancedFields value={advOpts} onChange={patchAdvanced} />
                {advChanged > 0 && (
                  <div className="adv-reset">
                    <button className="link small" onClick={resetAdvanced}>
                      恢复全局默认
                    </button>
                  </div>
                )}
              </>
            )}
          </section>
          )}

          <div className="modal-actions">
            <span className="modal-actions-info">
              {direct
                ? `${direct.kind === 'torrent' ? 'BT' : direct.kind.toUpperCase()} · ${fileName.trim() || direct.saveName}`
                : `已选 ${selectedCount} 条轨道`}
            </span>
            {probe && (
              <>
                <button
                  className="btn"
                  onClick={() => void startPlay()}
                  disabled={starting || playLoading || playableCount === 0}
                  title="使用系统原生 HLS 播放器在线预览"
                >
                  {playLoading ? '准备播放…' : '在线播放'}
                </button>
                <button
                  className="btn"
                  onClick={() => void startAndPlay()}
                  disabled={starting || selectedCount === 0 || !saveDir || playableCount === 0}
                  title="开始下载并立即播放：已下载分片读本地，未下载部分自动回源"
                >
                  {starting ? '提交中…' : '边下边播'}
                </button>
              </>
            )}
            <button
              className="btn primary"
              onClick={start}
              disabled={
                starting ||
                !saveDir ||
                (!direct && selectedCount === 0) ||
                (!!direct && direct.engineReady === false) ||
                (!!direct?.isHtml && !confirmedHtml)
              }
            >
              {starting ? '提交中…' : '开始下载'}
            </button>
          </div>
        </>
      )}

      {playing && (
        <StreamPlayerModal
          url={playing.url}
          title={playing.title}
          tracks={playing.tracks}
          onClose={() => setPlaying(null)}
        />
      )}

      {dirOpen && (
        <DirPicker
          initial={saveDir}
          onClose={() => setDirOpen(false)}
          onPick={(p) => {
            setSaveDirTouched(true)
            setSaveDir(p)
            setDirOpen(false)
          }}
        />
      )}
    </>
  )
}
