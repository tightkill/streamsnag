import { useCallback, useEffect, useMemo, useRef, useState, type DragEvent } from 'react'
import { api, fileToBase64 } from './api'
import { useEvents } from './useEvents'
import type {
  Health,
  JobView,
  OnboardingStatus,
  PlayTrack,
  ServerEvent,
  Settings,
  SystemInfo,
} from './types'
import { Sidebar } from './components/Sidebar'
import { TasksView } from './views/TasksView'
import { SettingsView } from './views/SettingsView'
import { NewTaskForm } from './views/NewTaskForm'
import { OnboardingView } from './views/OnboardingView'
import { Modal } from './components/Modal'
import { StreamPlayerModal } from './components/StreamPlayerModal'
import { openPlayerWindow } from './player'
import { inShell, relaunchApp, useUpdater } from './updater'

type View = 'tasks' | 'settings'

/** 打开新建弹窗时携带的预填内容：深链带来的 URL 或拖入的本地播放列表 */
interface NewTaskSeed {
  url?: string
  file?: { name: string; content: string }
  torrent?: { name: string; base64: string }
}

/** 支持的本地播放列表扩展名 */
const PLAYLIST_EXT = /\.(m3u8|m3u|mpd)$/i
/** 本地种子文件扩展名 */
const TORRENT_EXT = /\.torrent$/i



export default function App() {
  const [view, setView] = useState<View>('tasks')
  const [newOpen, setNewOpen] = useState(false)
  const [newSeed, setNewSeed] = useState<NewTaskSeed | null>(null)
  /** 任务级边下边播播放器（URL 指向 /api/jobs/{id}/play） */
  const [jobPlaying, setJobPlaying] = useState<{
    jobId: string
    url: string
    title?: string
    tracks?: PlayTrack[]
  } | null>(null)
  const [jobs, setJobs] = useState<JobView[]>([])
  const [health, setHealth] = useState<Health | null>(null)
  const [settings, setSettings] = useState<Settings | null>(null)
  const [system, setSystem] = useState<SystemInfo | null>(null)
  const [onboarding, setOnboarding] = useState<OnboardingStatus | null>(null)
  const [onboardingOpen, setOnboardingOpen] = useState(false)
  const onboardingChecked = useRef(false)
  // 内核 / ffmpeg 的更新进度（来自 transfer 事件）
  const [transfer, setTransfer] = useState<{
    scope: 'ffmpeg' | 'kernel'
    stage: string
    percent: number
    message?: string
  } | null>(null)
  const [loading, setLoading] = useState(false)
  const [toast, setToast] = useState('')
  // daemon 在线状态：由 /api/health 轮询驱动，侧边栏指示灯与设置页「服务」共用
  const [daemonOnline, setDaemonOnline] = useState(true)
  // 应用内自动更新：单一状态机，启动静默检查与设置页「应用更新」共用
  const updater = useUpdater()
  const [restartOpen, setRestartOpen] = useState(false)
  const silentChecked = useRef(false)
  const toastTimer = useRef<number | undefined>(undefined)

  const notify = useCallback((msg: string) => {
    setToast(msg)
    if (toastTimer.current) window.clearTimeout(toastTimer.current)
    toastTimer.current = window.setTimeout(() => setToast(''), 2600)
  }, [])

  const openJobPlay = useCallback(
    async (jobId: string, title?: string) => {
      try {
        const res = await api.createJobPlay(jobId)
        const opened = await openPlayerWindow({
          url: res.url,
          title,
          tracks: res.tracks,
          source: 'job',
        })
        if (opened) {
          setJobPlaying(null)
        } else {
          setJobPlaying({ jobId, url: res.url, title, tracks: res.tracks })
        }
      } catch (e) {
        notify((e as Error).message)
      }
    },
    [notify],
  )

  const loadJobs = useCallback(async () => {
    setLoading(true)
    try {
      const { jobs } = await api.listJobs()
      setJobs(jobs)
    } catch {
      /* 守护进程未就绪时忽略 */
    } finally {
      setLoading(false)
    }
  }, [])

  const loadSystem = useCallback(() => {
    api.system().then(setSystem).catch(() => {})
  }, [])

  const loadHealth = useCallback(() => {
    api
      .health()
      .then((h) => {
        setHealth(h)
        setDaemonOnline(true)
      })
      .catch(() => setDaemonOnline(false))
  }, [])

  // 每 5 秒探活一次 daemon（仅本机请求，开销可忽略）：
  // 掉线时侧边栏指示灯变红、设置页「服务」给出提示。
  useEffect(() => {
    const timer = window.setInterval(loadHealth, 5000)
    return () => window.clearInterval(timer)
  }, [loadHealth])

  const refreshSettings = useCallback(async () => {
    try {
      const r = await api.settings()
      setSettings((prev) =>
        prev && JSON.stringify(prev) === JSON.stringify(r.settings) ? prev : r.settings,
      )
      return r.settings
    } catch {
      return null
    }
  }, [])

  const loadOnboarding = useCallback(async () => {
    try {
      const r = await api.onboarding()
      setOnboarding(r)
      return r
    } catch {
      return null
    }
  }, [])

  useEffect(() => {
    api.health().then(setHealth).catch(() => setHealth(null))
    void refreshSettings()
    loadJobs()
    loadSystem()
  }, [loadJobs, loadSystem, refreshSettings])

  // 启动静默检查更新（仅壳内、仅一次、仅 autoCheck 开启时）：
  // 延迟 ~5s 等网络与 daemon 就绪；有新版本才轻提示，失败与"已是最新"都不打扰。
  useEffect(() => {
    if (!inShell() || silentChecked.current || !settings) return
    if (settings.updater?.autoCheck === false) return
    silentChecked.current = true
    const timer = window.setTimeout(() => {
      updater
        .check(true)
        .then((info) => {
          if (info) notify(`发现新版本 v${info.version}，可在 设置 → 服务 中更新`)
        })
        .catch(() => {})
    }, 5000)
    return () => window.clearTimeout(timer)
  }, [settings, updater, notify])

  // 安装完成后弹「重启应用以完成更新」Modal（App 级，任何页面都能看到）
  useEffect(() => {
    if (updater.state.phase === 'ready') setRestartOpen(true)
  }, [updater.state.phase])

  // 端到端自测通道：NM3U8DL_SHELL_SELFTEST=update 时壳会注入 window.__nm3Selftest，
  // 自动走「检查 → 下载安装 → relaunch」全链路（配合 NM3_UPDATE_ENDPOINT 本地联调）。
  const selftestRan = useRef(false)
  useEffect(() => {
    const w = window as unknown as { __nm3Selftest?: string }
    if (w.__nm3Selftest !== 'update' || selftestRan.current) return
    selftestRan.current = true
    console.info('[selftest] update 全链路自测开始')
    const timer = window.setTimeout(() => {
      updater
        .check()
        .then((info) => {
          if (!info) {
            console.info('[selftest] 已是最新，无需更新')
            return
          }
          console.info(`[selftest] 发现 ${info.version}，开始下载安装`)
          return updater.install().then(() => {
            console.info('[selftest] 安装完成，2s 后自动重启')
            window.setTimeout(() => void relaunchApp(), 2000)
          })
        })
        .catch((e) => console.error('[selftest] 更新失败:', e))
    }, 8000)
    return () => window.clearTimeout(timer)
  }, [updater])

  // 等 settings 到位再决定是否弹引导：引导里会直接改 settings 并保存。
  useEffect(() => {
    if (!settings || onboardingChecked.current) return
    onboardingChecked.current = true
    void loadOnboarding().then((r) => {
      if (r && !r.dismissed) setOnboardingOpen(true)
    })
  }, [settings, loadOnboarding])

  useEffect(() => {
    if (view === 'settings') loadSystem()
    document.querySelector('.main')?.scrollTo({ top: 0 })
  }, [view, loadSystem])

  // 打开新建任务时取一次最新设置：上次下载目录可能在刚结束的任务里更新过
  useEffect(() => {
    if (newOpen) void refreshSettings()
  }, [newOpen, refreshSettings])

  // Tauri 原生菜单/托盘通过 eval 调这个钩子（浏览器与薄启动器里不存在，无副作用）。
  useEffect(() => {
    const w = window as unknown as {
      __nm3Menu?: (action: string) => void
      __nm3DeepLink?: (url: string) => void
    }
    w.__nm3Menu = (action: string) => {
      if (action === 'new') {
        setNewSeed(null)
        setNewOpen(true)
      } else if (action === 'settings') setView('settings')
    }
    // P2.3 Deep link：nm3u8dl://open?url=… 由壳 eval 进来，打开弹窗并预填
    w.__nm3DeepLink = (url: string) => {
      setView('tasks')
      setNewSeed({ url })
      setNewOpen(true)
    }
    return () => {
      delete w.__nm3Menu
      delete w.__nm3DeepLink
    }
  }, [])

  // 拖拽本地文件进窗口：播放列表（.m3u8/.m3u/.mpd）走解析；.torrent 走种子导入。
  // Tauri 壳已 disable Tauri 层的拖拽接管，HTML5 drop 事件能到达这里；
  // WKWebView 的 File 对象拿不到绝对路径，所以走内容（localContent / base64）链路。
  const onDropFile = useCallback(
    async (e: DragEvent) => {
      e.preventDefault()
      const files = Array.from(e.dataTransfer.files || [])
      if (!files.length) return
      const torrent = files.find((f) => TORRENT_EXT.test(f.name))
      const playlist = files.find((f) => PLAYLIST_EXT.test(f.name))
      if (!torrent && !playlist) {
        notify('只支持拖入 .m3u8 / .mpd 播放列表或 .torrent 种子文件')
        return
      }
      try {
        if (torrent) {
          if (torrent.size > 32 * 1024 * 1024) {
            notify('种子文件过大（上限 32MB）')
            return
          }
          const base64 = await fileToBase64(torrent)
          setView('tasks')
          setNewSeed({ torrent: { name: torrent.name, base64 } })
          setNewOpen(true)
          return
        }
        const content = await playlist!.text()
        setView('tasks')
        setNewSeed({ file: { name: playlist!.name, content } })
        setNewOpen(true)
      } catch {
        notify('读取文件失败')
      }
    },
    [notify],
  )

  useEvents(
    (e: ServerEvent) => {
      if (e.type === 'job.progress') {
        setJobs((list) =>
          list.map((j) =>
            j.id === e.jobId
              ? {
                  ...j,
                  state: e.state,
                  bytes: e.bytes,
                  totalBytes: e.totalBytes,
                  speed: e.speed,
                  uploadSpeed: e.uploadSpeed ?? j.uploadSpeed,
                  peers: e.peers ?? j.peers,
                  seeders: e.seeders ?? j.seeders,
                  statusDetail: e.statusDetail ?? j.statusDetail,
                  eta: e.eta,
                  percent: e.percent,
                }
              : j,
          ),
        )
      } else if (e.type === 'job.state') {
        setJobs((list) => list.map((j) => (j.id === e.jobId ? { ...j, state: e.state } : j)))
      } else if (e.type === 'job.done') {
        loadJobs()
        loadSystem()
      } else if (e.type === 'transfer') {
        setTransfer({
          scope: e.scope,
          stage: e.stage,
          percent: e.percent ?? 0,
          message: e.message,
        })
        if (e.stage === 'done' || e.stage === 'failed') {
          loadSystem()
          loadHealth()
          if (onboardingOpen) void loadOnboarding()
        }
      } else if (e.type === 'logs.cleared') {
        loadJobs()
      } else if (e.type === 'queue') {
        loadJobs()
      } else if (e.type === 'job.log') {
        setJobs((list) =>
          list.map((j) =>
            j.id === e.jobId
              ? {
                  ...j,
                  logs: [...j.logs, { at: Date.now(), level: e.level, text: e.text }].slice(-300),
                }
              : j,
          ),
        )
      }
    },
    loadJobs,
  )

  const onCancel = async (id: string) => {
    try {
      await api.cancelJob(id)
    } catch (e) {
      notify((e as Error).message)
    }
  }

  const onResume = async (id: string, muxFormat?: string) => {
    try {
      await api.resumeJob(id, muxFormat)
      notify(muxFormat ? `已用 ${muxFormat.toUpperCase()} 继续下载` : '已继续下载')
      await loadJobs()
    } catch (e) {
      notify((e as Error).message)
    }
  }

  const onDelete = async (id: string) => {
    try {
      await api.deleteJob(id)
      await loadJobs()
      loadSystem()
    } catch (e) {
      notify((e as Error).message)
    }
  }

  const runBatch = useCallback(
    async (
      ids: string[],
      fn: (id: string) => Promise<unknown>,
      label: string,
      after?: () => void,
    ) => {
      if (ids.length === 0) return
      const results = await Promise.allSettled(ids.map((id) => fn(id)))
      const rejected = results.filter(
        (r): r is PromiseRejectedResult => r.status === 'rejected',
      )
      const ok = ids.length - rejected.length
      if (rejected.length === 0) {
        notify(`${label} ${ok} 个任务`)
      } else {
        const reason = (rejected[0].reason as Error)?.message || '未知错误'
        notify(`${label} ${ok} 个，${rejected.length} 个失败：${reason}`)
      }
      after?.()
      await loadJobs()
    },
    [loadJobs, notify],
  )

  const onBatchPause = useCallback(
    (ids: string[]) => runBatch(ids, (id) => api.cancelJob(id), '已暂停'),
    [runBatch],
  )

  const onBatchResume = useCallback(
    (ids: string[]) => runBatch(ids, (id) => api.resumeJob(id), '已继续'),
    [runBatch],
  )

  const onBatchDelete = useCallback(
    (ids: string[]) => runBatch(ids, (id) => api.deleteJob(id), '已移除', loadSystem),
    [runBatch, loadSystem],
  )

  const onReveal = async (id: string) => {
    try {
      await api.revealJob(id)
    } catch (e) {
      notify((e as Error).message)
    }
  }

  const onClearLogs = async (id: string) => {
    try {
      const r = await api.clearJobLogs(id)
      await loadJobs()
      notify(r.linesCleared > 0 ? `已清空 ${r.linesCleared} 条日志` : '该任务没有日志')
    } catch (e) {
      notify((e as Error).message)
    }
  }

  const onSaveSettings = async (next: Settings) => {
    const r = await api.saveSettings(next)
    setSettings(r.settings)
    loadSystem()
    api.health().then(setHealth).catch(() => {})
  }

  const onOnboardingChanged = () => {
    void loadOnboarding()
    void refreshSettings()
    loadHealth()
  }

  const onOnboardingDismissed = () => {
    setOnboardingOpen(false)
    onOnboardingChanged()
  }

  const rerunOnboarding = async () => {
    try {
      await api.setOnboarding('reset')
      await refreshSettings() // 防止旧的 completed 状态被下一次保存带回
      const r = await loadOnboarding()
      if (r) setOnboardingOpen(true)
    } catch (e) {
      notify((e as Error).message)
    }
  }

  const activeCount = useMemo(
    () =>
      jobs.filter((j) =>
        ['queued', 'preparing', 'downloading', 'merging', 'muxing', 'canceling'].includes(j.state),
      ).length,
    [jobs],
  )

  return (
    <div
      className="shell"
      onDragOver={(e) => e.preventDefault()}
      onDrop={(e) => void onDropFile(e)}
    >
      <Sidebar
        view={view}
        onNavigate={setView}
        taskCount={jobs.length}
        activeCount={activeCount}
        daemonOnline={daemonOnline}
        onNewTask={() => {
          setNewSeed(null)
          setNewOpen(true)
        }}
        kernelVersion={health?.kernel.version}
        version={health?.version || '0.1.0'}
      />

      <main className="main">
        <div className="view-stage" key={view}>
        {view === 'tasks' && (
          <TasksView
            jobs={jobs}
            loading={loading}
            onNew={() => {
              setNewSeed(null)
              setNewOpen(true)
            }}
            onRefresh={loadJobs}
            onCancel={onCancel}
            onResume={onResume}
            onDelete={onDelete}
            onReveal={onReveal}
            onClearLogs={onClearLogs}
            onPlayJob={(id) => {
              const job = jobs.find((j) => j.id === id)
              const title =
                job?.outputs[0]?.split('/').pop() || job?.saveName || undefined
              void openJobPlay(id, title)
            }}
            onBatchPause={onBatchPause}
            onBatchResume={onBatchResume}
            onBatchDelete={onBatchDelete}
          />
        )}

        {view === 'settings' &&
          (settings ? (
            <SettingsView
              settings={settings}
              health={health}
              system={system}
              daemonOnline={daemonOnline}
              onSave={onSaveSettings}
              onReloadSystem={loadSystem}
              onReloadHealth={loadHealth}
              onRerunOnboarding={() => void rerunOnboarding()}
              transfer={transfer}
              toast={notify}
              updater={updater}
            />
          ) : (
            <div className="empty">读取设置中…</div>
          ))}
        </div>
      </main>

      {onboardingOpen && settings && onboarding && (
        <OnboardingView
          status={onboarding}
          settings={settings}
          health={health}
          transfer={transfer}
          onSaveSettings={onSaveSettings}
          onChanged={onOnboardingChanged}
          onDismiss={onOnboardingDismissed}
          toast={notify}
        />
      )}

      {newOpen && (
        <Modal
          title="新建任务"
          subtitle="粘贴链接、导入种子或播放列表，自动识别流媒体 / HTTP / 磁力 BT"
          className="newtask-modal"
          onClose={() => {
            setNewOpen(false)
            setNewSeed(null)
          }}
          wide
        >
          <NewTaskForm
            settings={settings}
            toast={notify}
            initialUrl={newSeed?.url}
            localFile={newSeed?.file}
            localTorrent={newSeed?.torrent}
            onCreated={() => {
              setNewOpen(false)
              setNewSeed(null)
              setView('tasks')
              loadJobs()
              void refreshSettings()
            }}
            onPlayCreated={(jobId, title) => {
              setNewOpen(false)
              setNewSeed(null)
              setView('tasks')
              loadJobs()
              void refreshSettings()
              void openJobPlay(jobId, title)
            }}
          />
        </Modal>
      )}

      {jobPlaying && (
        <StreamPlayerModal
          url={jobPlaying.url}
          title={jobPlaying.title}
          tracks={jobPlaying.tracks}
          source="job"
          onClose={() => setJobPlaying(null)}
        />
      )}

      {restartOpen && updater.state.phase === 'ready' && (
        <Modal
          title="重启应用以完成更新"
          onClose={() => setRestartOpen(false)}
          footer={
            <div className="row" style={{ justifyContent: 'flex-end', gap: 8 }}>
              <button className="btn ghost" onClick={() => setRestartOpen(false)}>
                稍后
              </button>
              <button
                className="btn primary"
                onClick={() => {
                  setRestartOpen(false)
                  void relaunchApp()
                }}
              >
                立即重启
              </button>
            </div>
          }
        >
          <p>
            新版本 <strong>v{updater.state.info.version}</strong> 已安装完成，重启后生效。
          </p>
          <p className="muted small">
            重启会中断正在进行的下载任务，进度保留、重启后可续传。
          </p>
        </Modal>
      )}

      {toast && (
        <div className="toast" key={toast} role="status" aria-live="polite">
          {toast}
        </div>
      )}
    </div>
  )
}
