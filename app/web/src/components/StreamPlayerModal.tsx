import { useEffect, useRef, useState } from 'react'
import type Hls from 'hls.js'
import type { PlayTrack } from '../types'
import { Modal } from './Modal'

interface Props {
  url: string
  title?: string
  tracks?: PlayTrack[]
  /** online = 解析页在线预览；job = 任务边下边播（本地分片优先，缺失回源） */
  source?: 'online' | 'job'
  onClose: () => void
}

interface SurfaceProps {
  url: string
  tracks?: PlayTrack[]
  source?: 'online' | 'job'
  /** modal = 弹窗内嵌；window = 独立播放窗口占满内容区 */
  variant?: 'modal' | 'window'
}

type Phase = 'checking' | 'ready' | 'error'
type Engine = '' | 'hls' | 'native'

async function readHttpError(res: Response): Promise<string> {
  let msg = `HTTP ${res.status}${res.statusText ? ` ${res.statusText}` : ''}`
  try {
    const text = await res.text()
    if (!text.trim()) return msg
    try {
      const data = JSON.parse(text) as { error?: { message?: string } }
      if (data?.error?.message) return `${msg}：${data.error.message}`
    } catch {
      /* 非 JSON 响应 */
    }
    return `${msg}：${text.trim().slice(0, 180)}`
  } catch {
    return msg
  }
}

/**
 * 播放器主体：优先使用内置 hls.js（MSE），不可用时回退原生 HLS。
 * 播放前先用同源 fetch 预检播放列表，把 401/403/502 等真实错误展示出来，
 * 同时避免依赖 WKWebView 媒体加载器携带鉴权 Cookie 的不确定性。
 *
 * 弹窗（主窗口内）与独立播放窗口共用这一份逻辑。
 */
export function PlayerSurface({ url, tracks, source = 'online', variant = 'modal' }: SurfaceProps) {
  const videoRef = useRef<HTMLVideoElement | null>(null)
  const engineRef = useRef<Engine>('')
  const [attempt, setAttempt] = useState(0)
  const [phase, setPhase] = useState<Phase>('checking')
  const [engine, setEngine] = useState<Engine>('')
  const [error, setError] = useState('')

  useEffect(() => {
    let disposed = false
    let hls: Hls | null = null
    let controller: AbortController | null = null

    setPhase('checking')
    setError('')
    setEngine('')
    engineRef.current = ''

    const boot = async () => {
      const ctl = new AbortController()
      controller = ctl
      const checkPlaylist = async (target: string, label: string) => {
        let resp: Response
        try {
          resp = await fetch(target, { credentials: 'same-origin', signal: ctl.signal })
        } catch (e) {
          const err = e as Error
          if (err.name === 'AbortError') return
          throw new Error(`${label}请求失败：${err.message}`)
        }
        if (!resp.ok) {
          const detail = await readHttpError(resp)
          throw new Error(`${label}加载失败：${detail}`)
        }
        let text = ''
        try {
          text = await resp.text()
        } catch (e) {
          throw new Error(`${label}读取失败：${(e as Error).message}`)
        }
        if (!text.includes('#EXTM3U')) {
          throw new Error(
            `${label}格式异常：返回内容不是有效的 HLS 清单（可能被源站拦截或会话已过期）`,
          )
        }
      }
      try {
        await checkPlaylist(url, '主播放列表')
        if (disposed) return
        // 逐条预检实际要播放的音视频轨道，把上游 404/403 等真实原因提前暴露出来
        for (const t of tracks || []) {
          if (t.kind === 'subtitle') continue
          await checkPlaylist(t.url, t.kind === 'video' ? '视频轨道' : '音频轨道')
          if (disposed) return
        }
      } catch (e) {
        if (disposed) return
        setError(`播放前检查失败：${(e as Error).message}`)
        setPhase('error')
        return
      }
      if (disposed) return
      const video = videoRef.current
      if (!video) {
        setError('播放器初始化失败')
        setPhase('error')
        return
      }

      let HlsCtor: typeof Hls | null = null
      try {
        HlsCtor = (await import('hls.js')).default
      } catch {
        /* 加载失败时尝试原生回退 */
      }
      if (disposed) return
      const mseSupported = !!HlsCtor && HlsCtor.isSupported()
      const nativeSupported = video.canPlayType('application/vnd.apple.mpegurl') !== ''
      if (mseSupported && HlsCtor) {
        engineRef.current = 'hls'
        setEngine('hls')
        const h = new HlsCtor({
          enableWorker: true,
          backBufferLength: 90,
          // 回源拉取 + 解密可能略慢于单纯代理，给分片请求留足超时
          fragLoadingTimeOut: 60000,
        })
        hls = h
        let mediaRecovered = false
        h.on(HlsCtor.Events.ERROR, (_evt, data) => {
          if (disposed || !data.fatal) return
          if (data.type === HlsCtor.ErrorTypes.MEDIA_ERROR && !mediaRecovered) {
            mediaRecovered = true
            h.recoverMediaError()
            return
          }
          const resp = data.response as
            | { code?: number; data?: unknown; text?: string }
            | undefined
          let reason: string = data.details || data.type
          if (resp?.code) {
            let extra = ''
            const raw = typeof resp.data === 'string' ? resp.data : resp.text
            if (raw) {
              try {
                const parsed = JSON.parse(raw) as { error?: { message?: string } }
                if (parsed?.error?.message) extra = `：${parsed.error.message}`
              } catch {
                /* 非 JSON */
              }
            }
            reason = `HTTP ${resp.code}${extra}`
          }
          setError(`内置播放器播放失败：${reason}`)
          setPhase('error')
          h.destroy()
          if (hls === h) hls = null
        })
        h.on(HlsCtor.Events.MANIFEST_PARSED, () => {
          if (disposed) return
          setPhase('ready')
          video.play().catch(() => {})
        })
        h.attachMedia(video)
        h.loadSource(url)
      } else if (nativeSupported) {
        engineRef.current = 'native'
        setEngine('native')
        setPhase('ready')
        video.src = url
        video.play().catch(() => {})
      } else {
        setError('当前环境既不支持 MSE（hls.js）也不支持原生 HLS，无法在线播放；请直接下载后观看')
        setPhase('error')
      }
    }

    void boot()

    return () => {
      disposed = true
      controller?.abort()
      if (hls) {
        hls.destroy()
        hls = null
      }
      engineRef.current = ''
      const video = videoRef.current
      if (video) {
        video.pause()
        video.removeAttribute('src')
        video.load()
      }
    }
  }, [url, attempt])

  const onVideoError = () => {
    if (engineRef.current !== 'native') return
    const err = videoRef.current?.error
    const reason = err
      ? `code ${err.code}${err.message ? `（${err.message}）` : ''}`
      : '未知错误'
    setError(`系统原生播放器无法播放该流：${reason}`)
    setPhase('error')
  }

  const isWindow = variant === 'window'
  const engineLabel = engine === 'hls' ? '内置 hls.js' : engine === 'native' ? '系统原生 HLS' : ''

  return (
    <div className={`player-wrap${isWindow ? ' player-wrap-window' : ''}`}>
      <div className={`player-stage${isWindow ? ' player-stage-window' : ''}`}>
        <video
          key={attempt}
          ref={videoRef}
          className={`player-video${isWindow ? ' player-video-window' : ''}`}
          hidden={!!error}
          controls
          autoPlay
          playsInline
          onError={onVideoError}
        />
        {phase === 'checking' && !error && (
          <div className="player-overlay" role="status" aria-live="polite">
            <span className="spinner lg" aria-hidden="true" />
            <span>正在检查播放列表并初始化播放器…</span>
          </div>
        )}
        {error && (
          <div className="player-error-box" role="alert">
            <span className="player-error-icon" aria-hidden="true">
              <svg width="20" height="20" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.7">
                <circle cx="10" cy="10" r="7.5" />
                <path d="M10 6v4.6" strokeLinecap="round" />
                <circle cx="10" cy="13.6" r="0.9" fill="currentColor" stroke="none" />
              </svg>
            </span>
            <strong>无法播放</strong>
            <p>{error}</p>
            <div className="player-error-actions">
              <button className="btn primary small" onClick={() => setAttempt((a) => a + 1)}>
                重试
              </button>
              <span className="faint small">如仍失败，可关闭后重新解析链接，或直接开始下载</span>
            </div>
          </div>
        )}
      </div>
      <div className="player-meta">
        {error ? (
          <span>播放前检查失败，不会影响已经创建的任务</span>
        ) : (
          <span>
            {source === 'job'
              ? '已下载分片优先从本地读取，未下载部分自动回源（加密流由本机解密）。'
              : '流经本机 daemon 代理播放，沿用本次解析的 Cookie / Referer / UA 与代理出口。'}
          </span>
        )}
        {phase === 'ready' && engineLabel && <span className="badge">播放器：{engineLabel}</span>}
      </div>
    </div>
  )
}

export function StreamPlayerModal({ url, title, tracks, source = 'online', onClose }: Props) {
  const modeLabel = source === 'job' ? '边下边播' : '在线播放'
  return (
    <Modal title={title ? `${modeLabel} · ${title}` : modeLabel} onClose={onClose} wide>
      <PlayerSurface url={url} tracks={tracks} source={source} variant="modal" />
    </Modal>
  )
}
