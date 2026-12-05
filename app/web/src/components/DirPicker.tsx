import { useEffect, useRef, useState } from 'react'
import { api } from '../api'
import type { FsListing } from '../types'
import { Modal } from './Modal'

interface Props {
  initial?: string
  onClose: () => void
  onPick: (path: string) => void
}

interface ShellWindow {
  __nm3Shell?: boolean
  __nm3DirPicked?: (path: string | null) => void
}

/**
 * 目录选择，两种形态：
 * - Tauri 壳内（window.__nm3Shell 由 shell 注入）：先 fetch('nm3u8dl-shell://…')
 *   触发壳内注册的自定义 protocol（Tauri 自身 IPC 在 WKWebView 上也走这条路）；
 *   fetch 失败则回退 location.href 导航信号，由壳的 on_navigation 拦截。
 *   面板由壳弹出，结果经 window.__nm3DirPicked 回传，这里只显示等待提示。
 * - 浏览器 / 薄启动器壳：回退到原来的 HTTP 目录浏览（后端 /api/fs 已限制在
 *   主目录与 /Volumes），行为不变。
 */
export function DirPicker({ initial, onClose, onPick }: Props) {
  const shell = typeof window !== 'undefined' && (window as unknown as ShellWindow).__nm3Shell === true
  if (shell) return <NativeDirPicker initial={initial} onClose={onClose} onPick={onPick} />
  return <HttpDirPicker initial={initial} onClose={onClose} onPick={onPick} />
}

/** Tauri 壳内的原生面板形态：发信号、等回传。 */
function NativeDirPicker({ initial, onClose, onPick }: Props) {
  const [started, setStarted] = useState(false)
  const settled = useRef(false)

  useEffect(() => {
    const w = window as unknown as ShellWindow
    w.__nm3DirPicked = (path) => {
      if (settled.current) return
      settled.current = true
      delete w.__nm3DirPicked
      if (path) onPick(path)
      else onClose()
    }
    // 壳没有响应（理论上不该发生）时保留取消按钮兜底。
    const timer = window.setTimeout(() => setStarted(true), 1500)
    const initialQs = encodeURIComponent(initial ?? '')
    // 主通道：自定义 scheme protocol（Tauri IPC 同款机制，WKWebView 可靠）。
    fetch(`nm3u8dl-shell://localhost/pick?initial=${initialQs}`).catch(() => {
      // 备用通道：导航信号，由壳的 on_navigation 拦截（不会真正离开本页）。
      window.location.href = `nm3u8dl-shell://pick?initial=${initialQs}`
    })
    return () => {
      window.clearTimeout(timer)
      if (!settled.current) delete w.__nm3DirPicked
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  return (
    <Modal title="选择保存目录" onClose={onClose}>
      <p className="muted" style={{ margin: '12px 0' }}>
        已打开系统目录选择窗口，选中后自动回填。
      </p>
      <p className="faint small">{started ? '若没有弹出，请检查屏幕上的其他窗口。' : ''}</p>
    </Modal>
  )
}

/** 浏览器 / 薄启动器壳的 HTTP 目录浏览（原有实现，保持不变）。 */
function HttpDirPicker({ initial, onClose, onPick }: Props) {
  const [listing, setListing] = useState<FsListing | null>(null)
  const [error, setError] = useState('')
  const [loading, setLoading] = useState(true)

  const load = (path?: string) => {
    setLoading(true)
    setError('')
    api
      .fs(path)
      .then(setListing)
      .catch((e) => setError(e.message))
      .finally(() => setLoading(false))
  }

  useEffect(() => {
    load(initial)
  }, [initial])

  const crumbs = listing
    ? listing.path
        .split('/')
        .filter(Boolean)
        .map((seg, i, arr) => ({
          name: seg,
          path: '/' + arr.slice(0, i + 1).join('/'),
        }))
    : []

  return (
    <Modal
      title="选择保存目录"
      onClose={onClose}
      footer={
        <>
          <button className="btn ghost" onClick={onClose}>
            取消
          </button>
          <button
            className="btn primary"
            disabled={!listing}
            onClick={() => listing && onPick(listing.path)}
          >
            用这个目录
          </button>
        </>
      }
    >
      <div className="crumbs">
        <button className="link" onClick={() => load(listing?.home)}>
          ~
        </button>
        {crumbs.map((c) => (
          <span key={c.path}>
            <span className="sep">/</span>
            <button className="link" onClick={() => load(c.path)}>
              {c.name}
            </button>
          </span>
        ))}
      </div>

      {loading && <p className="muted">读取中…</p>}
      {error && <p className="error">{error}</p>}

      <div className="dir-list">
        {listing?.parent && (
          <button className="dir-row" onClick={() => load(listing.parent || undefined)}>
            <span className="dir-icon">
              <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.5">
                <path d="M7 11V3m0 0L3.5 6.5M7 3l3.5 3.5" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
            </span>
            上一级
          </button>
        )}
        {listing?.dirs.map((d) => (
          <button key={d.path} className="dir-row" onClick={() => load(d.path)}>
            <span className="dir-icon">
              <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.5">
                <path
                  d="M1.5 3.5A1.5 1.5 0 0 1 3 2h2.6l1.2 1.5H11a1.5 1.5 0 0 1 1.5 1.5v5.5A1.5 1.5 0 0 1 11 12H3a1.5 1.5 0 0 1-1.5-1.5v-7Z"
                  strokeLinejoin="round"
                />
              </svg>
            </span>
            {d.name}
          </button>
        ))}
        {listing && listing.dirs.length === 0 && <p className="muted">这里没有子目录</p>}
      </div>
    </Modal>
  )
}
