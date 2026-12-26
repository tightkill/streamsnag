import type { PlayTrack } from './types'
import { inShell } from './updater'

export interface PlayerRequest {
  url: string
  title?: string
  tracks?: PlayTrack[]
  source?: 'online' | 'job'
}

/**
 * 在 Tauri 壳内请求打开独立播放窗口（可单独移动/缩放/最小化，不遮挡主窗口）。
 * 返回 false 表示当前环境不是壳或壳未响应，调用方回退到主窗口内嵌弹窗。
 */
export async function openPlayerWindow(req: PlayerRequest): Promise<boolean> {
  if (!inShell()) return false
  const q = new URLSearchParams()
  q.set('url', req.url)
  if (req.title) q.set('title', req.title)
  if (req.tracks && req.tracks.length > 0) q.set('tracks', JSON.stringify(req.tracks))
  q.set('source', req.source || 'online')
  try {
    const resp = await fetch(`nm3u8dl-shell://localhost/player?${q.toString()}`)
    return resp.ok
  } catch {
    // 备用通道：导航信号由壳的 on_navigation 拦截（不会真正离开当前页）
    window.location.href = `nm3u8dl-shell://player?${q.toString()}`
    return true
  }
}
