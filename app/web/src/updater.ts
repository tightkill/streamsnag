// 应用内自动更新：检测 → 下载（进度）→ 安装 → relaunch。
// 只在 Tauri 壳内可用（window.__nm3Shell 标记）；浏览器形态整块不可用，
// 由 UI 层隐藏并给出「前往下载页」外链兜底。
import { useCallback, useMemo, useRef, useState } from 'react'
import { check, type Update } from '@tauri-apps/plugin-updater'
import { relaunch } from '@tauri-apps/plugin-process'

/** GitHub Releases 页（降级路径外链） */
export const RELEASES_PAGE_URL = 'https://github.com/tightkill/streamsnag/releases/latest'

/** Tauri 壳标记：非壳环境（普通浏览器）返回 false，UI 整块隐藏 */
export function inShell(): boolean {
  return (
    typeof window !== 'undefined' &&
    (window as unknown as { __nm3Shell?: boolean }).__nm3Shell === true
  )
}

export interface UpdateInfo {
  /** 新版本号（latest.json 的 version） */
  version: string
  /** release notes（latest.json 的 notes 字段） */
  notes: string
  /** 当前运行的应用版本 */
  currentVersion: string
  /** 插件原始对象，交给 downloadAndInstall 用 */
  raw: Update
}

export interface UpdateProgress {
  downloaded: number
  total: number | null
  /** total 未知时为 -1，UI 退化为不确定进度条 */
  percent: number
  /** 近 0.5s 滑动窗口的下载速度（字节/秒） */
  speed: number
}

export type UpdaterState =
  | { phase: 'idle'; upToDate?: boolean }
  | { phase: 'checking' }
  | { phase: 'available'; info: UpdateInfo }
  | { phase: 'downloading'; progress: UpdateProgress }
  | { phase: 'ready'; info: UpdateInfo }
  | { phase: 'error'; message: string }

/**
 * 拉取 latest.json 对比版本。返回 null 表示已是最新；
 * 抛错表示检查失败（网络/endpoint 不可达/JSON 不合法）。
 */
export async function checkUpdate(): Promise<UpdateInfo | null> {
  const u = await check()
  if (!u) return null
  return {
    version: u.version,
    notes: (u.body ?? '').trim(),
    currentVersion: u.currentVersion,
    raw: u,
  }
}

/**
 * 下载并安装更新包。onProgress 回传百分比与速度；
 * macOS 上 tauri updater 下载 .app.tar.gz → minisign 校验 → 解包替换 .app。
 * resolve 后应用已替换完毕，等 relaunch。
 */
export async function downloadAndInstall(
  update: Update,
  onProgress: (p: UpdateProgress) => void,
): Promise<void> {
  let downloaded = 0
  let total: number | null = null
  let lastAt = performance.now()
  let lastBytes = 0
  let speed = 0
  const report = () => {
    onProgress({
      downloaded,
      total,
      percent: total && total > 0 ? Math.min(100, (downloaded / total) * 100) : -1,
      speed,
    })
  }
  await update.downloadAndInstall((event) => {
    if (event.event === 'Started') {
      total = event.data.contentLength ?? null
      report()
    } else if (event.event === 'Progress') {
      downloaded += event.data.chunkLength
      const now = performance.now()
      if (now - lastAt >= 500) {
        speed = ((downloaded - lastBytes) * 1000) / (now - lastAt)
        lastAt = now
        lastBytes = downloaded
      }
      report()
    } else if (event.event === 'Finished') {
      speed = 0
      downloaded = total ?? downloaded
      report()
    }
  })
}

/** 重启应用以完成更新（壳的 RunEvent::Exit 会先回收 daemon） */
export function relaunchApp(): Promise<void> {
  return relaunch()
}

/**
 * 更新流程的单一状态机：App 持有一份，启动静默检查与设置页共用，
 * 避免重复检查、也保证安装完成后 Modal 与页面状态全局一致。
 */
export function useUpdater() {
  const [state, setState] = useState<UpdaterState>({ phase: 'idle' })
  // 保存 available 阶段拿到的原始 Update，install 时复用
  const pending = useRef<Update | null>(null)

  /**
   * 检查更新。
   * 返回值给调用方区分文案：null = 已是最新（手动检查时提示）。
   * silent = 启动静默检查：失败不上抛（由调用方吞掉）。
   */
  const check = useCallback(async (silent = false): Promise<UpdateInfo | null> => {
    setState({ phase: 'checking' })
    try {
      const info = await checkUpdate()
      if (info) {
        pending.current = info.raw
        setState({ phase: 'available', info })
      } else {
        pending.current = null
        setState({ phase: 'idle', upToDate: true })
      }
      return info
    } catch (e) {
      pending.current = null
      setState({ phase: 'error', message: (e as Error).message || String(e) })
      if (silent) return null
      throw e
    }
  }, [])

  /** 下载并安装。resolve 后进入 ready，等待用户确认 relaunch。 */
  const install = useCallback(async (): Promise<void> => {
    const update = pending.current
    if (!update) return
    setState({ phase: 'downloading', progress: { downloaded: 0, total: null, percent: -1, speed: 0 } })
    try {
      await downloadAndInstall(update, (progress) => {
        setState({ phase: 'downloading', progress })
      })
    } catch (e) {
      // 校验失败 / 签名不匹配 / 磁盘写入失败都归到 error，UI 给下载页外链兜底
      setState({ phase: 'error', message: (e as Error).message || String(e) })
      throw e
    }
    // downloadAndInstall resolve = 已下载、校验通过并完成 .app 替换
    setState({ phase: 'ready', info: { version: update.version, notes: update.body ?? '', currentVersion: update.currentVersion, raw: update } })
  }, [])

  /** 关闭提示 / 回到 idle（例如用户点「稍后」后清除错误提示） */
  const dismiss = useCallback(() => setState({ phase: 'idle' }), [])

  // 返回对象必须 memo：App 的 effect 以它为依赖，若每次渲染都是新对象，
  // effect 会被高频重渲染（如 5s 健康轮询）反复拆装，内部定时器永远无法触发。
  return useMemo(() => ({ state, check, install, dismiss }), [state, check, install, dismiss])
}

export type Updater = ReturnType<typeof useUpdater>
