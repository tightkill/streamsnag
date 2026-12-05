import { useEffect, useState } from 'react'
import { api } from '../api'
import type { ProbeResponse, Settings } from '../types'
import { DirPicker } from '../components/DirPicker'
import { StreamPicker, defaultSelection, type Selection } from '../components/StreamPicker'

interface Props {
  settings?: Settings | null
  onCreated: () => void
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

export function NewTaskForm({ settings, onCreated, toast, initialUrl, localFile }: Props) {
  const [url, setUrl] = useState(initialUrl ?? '')
  const [headersText, setHeadersText] = useState('')
  const [advanced, setAdvanced] = useState(false)
  const [useBrowserUA, setUseBrowserUA] = useState(false)
  const [probing, setProbing] = useState(false)
  const [probe, setProbe] = useState<ProbeResponse | null>(null)
  const [selection, setSelection] = useState<Selection>(EMPTY)
  const [fileName, setFileName] = useState('')
  const [saveDir, setSaveDir] = useState('')
  const [dirOpen, setDirOpen] = useState(false)
  const [proxyMode, setProxyMode] = useState('rule')
  const [probeProxy, setProbeProxy] = useState('rule')
  const [customProxy, setCustomProxy] = useState('')
  const [muxFormat, setMuxFormat] = useState<string>('')
  const [error, setError] = useState('')
  const [starting, setStarting] = useState(false)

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

  // 默认保存目录：设置里的优先，否则 ~/Movies
  useEffect(() => {
    if (saveDir) return
    const configured = settings?.storage.defaultSaveDir?.trim()
    if (configured) {
      setSaveDir(configured)
      return
    }
    api
      .fs()
      .then((l) => setSaveDir(`${l.home}/Movies`))
      .catch(() => {})
  }, [settings, saveDir])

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

  const doProbe = async (overrideHeaders?: string[], local?: { name: string; content: string }) => {
    const target = url.trim()
    if (!local && !target) return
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

  const start = async () => {
    if (!probe) return
    setStarting(true)
    setError('')
    try {
      const ext = muxFormat === 'mkv' ? 'mkv' : muxFormat === 'mp4' ? 'mp4' : 'ts'
      const typed = fileName.trim()
      const name = typed
        ? /\.[a-z0-9]{2,5}$/i.test(typed)
          ? typed
          : `${typed}.${ext}`
        : probe.saveName
      const res = await api.createJob({
        url: probe.url,
        probeId: probe.probeId,
        saveDir,
        saveName: name,
        headers,
        video: selection.video,
        audio: selection.audio,
        subtitle: selection.subtitle,
        proxy: proxyMode,
      })
      toast(`已加入队列：${res.saveName}`)
      setProbe(null)
      setUrl('')
      onCreated()
    } catch (e) {
      setError((e as Error).message)
    } finally {
      setStarting(false)
    }
  }

  const selectedCount =
    selection.video.length + selection.audio.length + selection.subtitle.length
  const probeOverride = probe?.proxyOverride?.trim() || ''
  // 自定义地址不在固定选项里，补一条，避免下载时又变回全局代理
  const customProbeProxy =
    probeOverride && !['rule', 'direct', 'system'].includes(probeOverride) ? probeOverride : ''

  return (
    <>
      <div className="card">
        <div className="row">
          {localFile ? (
            <input className="grow" value={`本地播放列表：${localFile.name}`} disabled />
          ) : (
            <input
              className="grow"
              placeholder="粘贴 m3u8 / mpd 链接"
              value={url}
              onChange={(e) => setUrl(e.target.value)}
              onKeyDown={(e) => e.key === 'Enter' && doProbe()}
            />
          )}
          {localFile ? (
            <span className="faint small">{probing ? '解析中…' : '已解析'}</span>
          ) : (
            <button
              className="btn primary"
              onClick={() => doProbe()}
              disabled={probing || !url.trim()}
            >
              {probing ? '解析中…' : '解析'}
            </button>
          )}
        </div>
        {!localFile && !url.trim() && (
          <div className="row" style={{ marginTop: 4 }}>
            <button className="link small" onClick={() => void pasteFromClipboard()}>
              从剪贴板粘贴
            </button>
          </div>
        )}
        {!localFile && (
          <div className="row wrap" style={{ marginTop: 8 }}>
            <span className="faint small" style={{ minWidth: 56 }}>解析出口</span>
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
        {/* 403/401 时下面已有「填写 Cookie / Referer」按钮，这里不再重复入口 */}
        {!(error && /\b(403|401)\b/.test(error)) && (
          <div className="row" style={{ marginTop: 8 }}>
            <button className="link small" onClick={() => setAdvanced((v) => !v)}>
              {advanced ? '收起请求头' : '需要 Cookie / Referer？'}
            </button>
          </div>
        )}
        {advanced && (
          <label className="radio-row" style={{ marginTop: 8 }}>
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
        )}
        {advanced && (
          <textarea
            style={{ width: '100%', marginTop: 8, resize: 'vertical' }}
            rows={3}
            placeholder={'每行一条，例如：\nCookie: a=b\nReferer: https://example.com'}
            value={headersText}
            onChange={(e) => setHeadersText(e.target.value)}
          />
        )}
        {error && <p className="error small" style={{ marginTop: 8 }}>{error}</p>}
        {error && /\b(403|401)\b/.test(error) && (
          <div className="row wrap" style={{ marginTop: 8, gap: 8 }}>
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
            <button className="btn small" onClick={() => setAdvanced(true)}>
              填写 Cookie / Referer
            </button>
            <span className="faint small">站点常用这两招拦直链</span>
          </div>
        )}
      </div>

      {probe && (
        <>
          <div className="card">
            <h2>
              {probe.totalStreams} 条轨道
              <span className="muted small" style={{ fontWeight: 400 }}>
                {' '}
                · 已选 {selectedCount} · {probe.isLive ? '直播' : '点播'}
              </span>
            </h2>

            <StreamPicker streams={probe.streams} selection={selection} onChange={setSelection} />
          </div>

          <div className="card">
            <h2>输出</h2>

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
                <input className="grow" value={saveDir} onChange={(e) => setSaveDir(e.target.value)} />
                <button className="btn" onClick={() => setDirOpen(true)}>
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

          </div>

          <div className="modal-actions">
            <span className="faint small">已选 {selectedCount} 条轨道</span>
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

      {dirOpen && (
        <DirPicker
          initial={saveDir}
          onClose={() => setDirOpen(false)}
          onPick={(p) => {
            setSaveDir(p)
            setDirOpen(false)
          }}
        />
      )}
    </>
  )
}
