import { useEffect, useMemo, useRef, useState } from 'react'
import { api } from '../api'
import type { AdvancedOptions, PlayTrack, ProbeResponse, Settings } from '../types'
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
}

const EMPTY: Selection = { video: [], audio: [], subtitle: [] }

/** 剪贴板内容像不像一条可下载的流：http(s) 且 .m3u8/.mpd 结尾（可带查询串）或含 m3u8 关键词 */
function looksLikeStreamUrl(s: string): boolean {
  return /^https?:\/\/\S+$/i.test(s) && (/\.m3u8([?#]|$)/i.test(s) || /\.mpd([?#]|$)/i.test(s) || /m3u8/i.test(s))
}

/** 多数 CDN 会拒绝非浏览器 UA，403 时点一下就能过 */
const BROWSER_UA =
  'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15'

export function NewTaskForm({ settings, onCreated, onPlayCreated, toast, initialUrl, localFile }: Props) {
  const [url, setUrl] = useState(initialUrl ?? '')
  const [headersText, setHeadersText] = useState('')
  const [advanced, setAdvanced] = useState(false)
  const [useBrowserUA, setUseBrowserUA] = useState(false)
  const [probing, setProbing] = useState(false)
  const [probe, setProbe] = useState<ProbeResponse | null>(null)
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

  // 剪贴板预填（只预填，不自动建任务）：WKWebView 可能拒绝 readText（无权限/无手势），
  // 失败时静默，用户可用下面的「从剪贴板粘贴」按钮（点击是合法手势）兜底。
  useEffect(() => {
    if (initialUrl || localFile || url.trim()) return
    void navigator.clipboard
      .readText()
      .then((text) => {
        const t = (text || '').trim()
        if (t && looksLikeStreamUrl(t)) {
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
    setError('')
    toast(`已导入 cURL：链接 + ${parsed.headers.length} 条请求头`)
    return true
  }

  const pasteFromClipboard = async () => {
    try {
      const t = ((await navigator.clipboard.readText()) || '').trim()
      if (t && looksLikeStreamUrl(t)) {
        setUrl(t)
      } else {
        toast('剪贴板里没有 m3u8 / mpd 链接')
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
    try {
      const res = await api.probe(
        local ? '' : target,
        overrideHeaders ?? headers,
        undefined,
        effectiveProxy,
        local,
      )
      setProbe(res)
      setSelection(defaultSelection(res.streams))
      setFileName('')
      // 解析成功后收起请求头编辑区，把空间让给轨道列表；请求头仍保留在状态里
      setAdvanced(false)
      // 下载默认沿用本次解析的出口，避免「直连解析、代理下载」又 403；
      // 本地文件没有网络出口一说，直接强制直连。
      setProxyMode(local ? 'direct' : res.proxyOverride || 'rule')
      setMuxFormat(settings?.merge.muxFormat || 'mp4')
    } catch (e) {
      setError((e as Error).message)
      setProbe(null)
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

  const buildJobReq = () => {
    if (!probe) return null
    const ext = muxFormat === 'mkv' ? 'mkv' : muxFormat === 'mp4' ? 'mp4' : 'ts'
    const typed = fileName.trim()
    const name = typed
      ? /\.[a-z0-9]{2,5}$/i.test(typed)
        ? typed
        : `${typed}.${ext}`
      : probe.saveName
    return {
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

  const start = async () => {
    const input = buildJobReq()
    if (!input) return
    setStarting(true)
    setError('')
    try {
      const res = await api.createJob(input)
      toast(`已加入队列：${res.saveName}`)
      setProbe(null)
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
    probeOverride && !['rule', 'direct', 'system'].includes(probeOverride) ? probeOverride : ''
  const hasAuth = manualHeaders.some((h) => /^(cookie|referer|authorization)\s*:/i.test(h))
  const isDenied = !!error && /\b(403|401)\b/.test(error)

  return (
    <>
      <section className="card probe-card">
        <div className="card-head">
          <div>
            <h2>解析链接</h2>
            <p className="muted small">
              粘贴 m3u8 / mpd 地址；需要浏览器 Cookie 时，粘贴 cURL 可自动带入请求头
            </p>
          </div>
        </div>

        <div className="url-row">
          {localFile ? (
            <input className="grow" value={`本地播放列表：${localFile.name}`} disabled />
          ) : (
            <input
              className="grow url-input"
              placeholder="粘贴 m3u8 / mpd 链接，或直接粘贴浏览器 cURL"
              value={url}
              onChange={(e) => {
                const v = e.target.value
                if (/^\s*curl(\s|$)/i.test(v)) {
                  applyCurl(v)
                  return
                }
                setUrl(v)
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
          )}
          {localFile ? (
            <span className="pill">{probing ? '解析中…' : '已解析'}</span>
          ) : (
            <button
              className="btn primary lg"
              onClick={() => void doProbe()}
              disabled={probing || !url.trim()}
            >
              {probing ? '解析中…' : '解析'}
            </button>
          )}
        </div>

        {!localFile && (
          <div className="url-tools">
            {!url.trim() && (
              <button className="btn ghost small" onClick={() => void pasteFromClipboard()}>
                从剪贴板粘贴链接
              </button>
            )}
            <button className="btn ghost small" onClick={() => void pasteCurlFromClipboard()}>
              粘贴浏览器 cURL
            </button>
            <button
              className={`btn ghost small${advanced ? ' active' : ''}`}
              onClick={() => setAdvanced((v) => !v)}
            >
              {advanced ? '收起请求头' : '手动填写 Cookie / Referer'}
            </button>
            {hasAuth && <span className="badge accent">已带鉴权请求头</span>}
            {!hasAuth && manualHeaders.length > 0 && (
              <span className="badge">已填 {manualHeaders.length} 条请求头</span>
            )}
          </div>
        )}

        {!localFile && (
          <div className="proxy-line">
            <span className="field-label">解析出口</span>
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
            <span className="faint small">仅本次解析生效，不改设置</span>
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
        {isDenied && (
          <div className="error-actions">
            <button
              className="btn small"
              onClick={async () => {
                setUseBrowserUA(true)
                setAdvanced(true)
                await doProbe([`User-Agent: ${BROWSER_UA}`, ...manualHeaders])
              }}
            >
              用浏览器 UA 重试
            </button>
            <button className="btn small primary" onClick={() => void pasteCurlFromClipboard()}>
              粘贴浏览器 cURL
            </button>
            <button className="btn small" onClick={() => setAdvanced(true)}>
              手动填写请求头
            </button>
            <span className="faint small">站点常用 UA / Referer / Cookie 拦直链</span>
          </div>
        )}
      </section>

      {probe && (
        <>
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

          <section className="card">
            <h2>输出设置</h2>

            <div className="field">
              <label>文件名</label>
              <input
                placeholder={`${probe.saveName}.mp4`}
                value={fileName}
                onChange={(e) => setFileName(e.target.value)}
              />
              <div className="hint">
                可以直接写扩展名决定容器：<code>.mp4</code> / <code>.mkv</code> /{' '}
                <code>.ts</code>（留空则用 {probe.saveName}）
              </div>
            </div>

            <div className="field">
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

            <div className="field">
              <label>混流</label>
              <select value={muxFormat} onChange={(e) => setMuxFormat(e.target.value)}>
                <option value="mp4">mp4</option>
                <option value="mkv">mkv（兼容性更好）</option>
                <option value="none">不混流，只留合并结果</option>
              </select>
              <div className="hint">
                带 <code>timed_id3</code> 之类数据轨的流，mp4 容器会失败，换 mkv 通常能过
              </div>
            </div>

            <div className="field">
              <label>网络代理</label>
              <div className="row wrap">
                <select value={proxyMode} onChange={(e) => setProxyMode(e.target.value)}>
                  <option value="rule">
                    {probeOverride ? '跟随规则（可能与本次解析不同）' : `跟随规则 · ${probe.proxy}`}
                  </option>
                  <option value="direct">强制直连</option>
                  <option value="system">强制系统代理</option>
                  {customProbeProxy && (
                    <option value={customProbeProxy}>本次解析 · {customProbeProxy}</option>
                  )}
                </select>
                <span className="faint small">
                  {probeOverride
                    ? `本次解析出口 ${probe.proxy}`
                    : probe.proxyRule
                      ? `命中规则 ${probe.proxyRule}`
                      : '未命中规则，按全局设置'}
                </span>
              </div>
            </div>
          </section>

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

          <div className="modal-actions">
            <span className="faint small">已选 {selectedCount} 条轨道</span>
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
            <button
              className="btn primary"
              onClick={start}
              disabled={starting || selectedCount === 0 || !saveDir}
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
