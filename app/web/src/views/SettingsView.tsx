import { useEffect, useRef, useState } from 'react'
import { useTheme, type ThemeMode } from '../theme'
import { api, fileToBase64, humanBytes } from '../api'
import type {
  EngineStatusResponse,
  FfmpegSource,
  Health,
  KernelList,
  P2POptions,
  ReleaseInfo,
  ResolvedProxy,
  Settings,
  SystemInfo,
  TrackerStatusResponse,
} from '../types'
import { DirPicker } from '../components/DirPicker'
import { AdvancedFields } from '../components/AdvancedFields'
import { withAdvancedDefaults } from '../advanced'
import { RELEASES_PAGE_URL, inShell, type Updater } from '../updater'

type Section = 'service' | 'engines' | 'appearance' | 'download' | 'p2p' | 'advanced' | 'network' | 'merge' | 'storage'

function normalizeSettings(s: Settings): Settings {
  return {
    ...s,
    advanced: withAdvancedDefaults(s.advanced),
    p2p: {
      enableDht: s.p2p?.enableDht ?? true,
      enablePex: s.p2p?.enablePex ?? true,
      enableLpd: s.p2p?.enableLpd ?? false,
      maxPeers: s.p2p?.maxPeers ?? 55,
      listenPort: s.p2p?.listenPort ?? 0,
      seedTime: s.p2p?.seedTime ?? 0,
      uploadLimit: s.p2p?.uploadLimit ?? '',
      downloadLimit: s.p2p?.downloadLimit ?? '',
      trackers: s.p2p?.trackers ?? [],
      trackerUrls: s.p2p?.trackerUrls ?? [],
      trackerUpdateIntervalHours: s.p2p?.trackerUpdateIntervalHours ?? 24,
    },
  }
}

/** 路径太长：只保留末尾两三层，完整路径放 title 里 */
function shortPath(p: string, keep = 3): string {
  const parts = p.split('/').filter(Boolean)
  if (parts.length <= keep) return p
  return '…/' + parts.slice(-keep).join('/')
}

/** 从 "ffmpeg version 9.0 Copyright …" 里取版本号 */
function ffVersion(v?: string | null): string {
  const m = /ffmpeg version (\S+)/.exec(v ?? '')
  return m ? m[1] : ''
}

/** 更新下载的阶段文案（内核与 ffmpeg 共用） */
function transferLabel(stage: string): string {
  switch (stage) {
    case 'resolving':
      return '获取版本信息'
    case 'downloading':
      return '下载中'
    case 'verifying':
      return '校验中'
    case 'extracting':
      return '解压中'
    case 'failed':
      return '失败'
    default:
      return stage
  }
}

const SETTINGS_ICONS: Record<Section, JSX.Element> = {
  service: (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4">
      <rect x="2" y="2.5" width="12" height="4.2" rx="1.4" />
      <rect x="2" y="9.3" width="12" height="4.2" rx="1.4" />
      <path d="M4.5 4.6h.01M4.5 11.4h.01" strokeLinecap="round" strokeWidth="1.8" />
    </svg>
  ),
  engines: (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4">
      <rect x="4.6" y="4.6" width="6.8" height="6.8" rx="1.6" />
      <path d="M6.6 1.8v2.8M9.4 1.8v2.8M6.6 11.4v2.8M9.4 11.4v2.8M1.8 6.6h2.8M1.8 9.4h2.8M11.4 6.6h2.8M11.4 9.4h2.8" strokeLinecap="round" />
    </svg>
  ),
  download: (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4">
      <path d="M8 2.4v7.2m0 0L5.2 6.8M8 9.6l2.8-2.8" strokeLinecap="round" strokeLinejoin="round" />
      <path d="M2.6 10.6v1.8a1.4 1.4 0 0 0 1.4 1.4h8a1.4 1.4 0 0 0 1.4-1.4v-1.8" strokeLinecap="round" />
    </svg>
  ),
  p2p: (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4">
      <circle cx="4" cy="3.6" r="1.7" />
      <circle cx="12" cy="6.2" r="1.7" />
      <circle cx="6" cy="12.4" r="1.7" />
      <path d="m5.1 4.8 5 1M4.8 5.2l.9 5.4M11.7 7.6l-4.3 3.6" strokeLinecap="round" />
    </svg>
  ),
  network: (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4">
      <circle cx="8" cy="8" r="5.8" />
      <path d="M2.2 8h11.6M8 2.2c1.8 1.7 2.7 3.7 2.7 5.8S9.8 12.1 8 13.8M8 2.2C6.2 3.9 5.3 5.9 5.3 8s.9 4.1 2.7 5.8" />
    </svg>
  ),
  merge: (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4">
      <rect x="1.8" y="3" width="12.4" height="10" rx="2" />
      <path d="M1.8 6.2h12.4M6.2 6.2v6.8M9.8 6.2v6.8" />
      <path d="M4 1.6v1.4M12 1.6v1.4M4 13v1.4M12 13v1.4" strokeLinecap="round" opacity="0.55" />
    </svg>
  ),
  storage: (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4">
      <rect x="2" y="3" width="12" height="4.4" rx="1.5" />
      <rect x="2" y="8.6" width="12" height="4.4" rx="1.5" />
      <path d="M4.6 5.2h.01M4.6 10.8h.01" strokeLinecap="round" strokeWidth="1.9" />
    </svg>
  ),
  appearance: (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4">
      <circle cx="8" cy="8" r="5.6" />
      <path d="M8 2.4a5.6 5.6 0 0 1 0 11.2V2.4Z" fill="currentColor" stroke="none" />
    </svg>
  ),
  advanced: (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4">
      <path d="M2.4 4.2h11.2M2.4 8h11.2M2.4 11.8h11.2" strokeLinecap="round" />
      <circle cx="5.4" cy="4.2" r="1.5" fill="var(--bg-surface)" />
      <circle cx="10.4" cy="8" r="1.5" fill="var(--bg-surface)" />
      <circle cx="6.4" cy="11.8" r="1.5" fill="var(--bg-surface)" />
    </svg>
  ),
}

const SECTIONS: { key: Section; label: string; group: string }[] = [
  { key: 'service', label: '服务', group: '概览' },
  { key: 'engines', label: '引擎与内核', group: '概览' },
  { key: 'download', label: '下载', group: '下载与网络' },
  { key: 'p2p', label: 'P2P / BT', group: '下载与网络' },
  { key: 'network', label: '网络与代理', group: '下载与网络' },
  { key: 'merge', label: '合并与工具', group: '下载与网络' },
  { key: 'storage', label: '存储', group: '系统' },
  { key: 'appearance', label: '外观', group: '系统' },
  { key: 'advanced', label: '高级参数', group: '系统' },
]

const SECTION_GROUPS = ['概览', '下载与网络', '系统'].map((name) => ({
  name,
  items: SECTIONS.filter((s) => s.group === name),
}))

export interface TransferState {
  scope: 'ffmpeg' | 'kernel'
  stage: string
  percent: number
  message?: string
}

interface Props {
  settings: Settings
  health?: Health | null
  system?: SystemInfo | null
  /** daemon 探活结果（/api/health 轮询） */
  daemonOnline: boolean
  onSave: (next: Settings) => Promise<void>
  onReloadSystem: () => void
  onReloadHealth?: () => void
  onRerunOnboarding?: () => void
  transfer?: TransferState | null
  toast: (msg: string) => void
  /** 应用内自动更新状态机（App 持有，浏览器形态下 UI 整块隐藏） */
  updater: Updater
}

export function SettingsView({
  settings,
  health,
  system,
  daemonOnline,
  onSave,
  onReloadSystem,
  onReloadHealth,
  onRerunOnboarding,
  transfer,
  toast,
  updater,
}: Props) {
  const [section, setSection] = useState<Section>('service')
  const cleanSettings = normalizeSettings(settings)
  const [draft, setDraft] = useState<Settings>(() => normalizeSettings(settings))
  const [saving, setSaving] = useState(false)
  const [dirOpen, setDirOpen] = useState(false)
  const [savedTick, setSavedTick] = useState(0)

  useEffect(() => setDraft(normalizeSettings(settings)), [settings])

  // 切换二级分类时回到页面顶部，避免停留在上一页的滚动位置
  useEffect(() => {
    document.querySelector('.main')?.scrollTo({ top: 0 })
  }, [section])

  const dirty = JSON.stringify(draft) !== JSON.stringify(cleanSettings)
  const patch = (p: Partial<Settings>) => setDraft({ ...draft, ...p })

  const save = async () => {
    setSaving(true)
    try {
      await onSave(draft)
      setSavedTick((t) => t + 1)
      toast('设置已保存')
    } catch (e) {
      toast((e as Error).message)
    } finally {
      setSaving(false)
    }
  }

  /** 自动检查开关：切换即存（和 ffmpeg 下载源一样的即时保存策略） */
  const toggleAutoCheck = async (v: boolean) => {
    const next = { ...draft, updater: { autoCheck: v } }
    patch({ updater: { autoCheck: v } })
    try {
      await onSave(next)
      toast(v ? '已开启自动检查更新' : '已关闭自动检查更新')
    } catch (e) {
      toast((e as Error).message)
    }
  }

  return (
    <div>
      <div className="page-head">
        <div>
          <h1>设置</h1>
          <p>改动后点右上角保存；代理与调度类设置对本机全局生效</p>
        </div>
        <div className="row">
          {onRerunOnboarding && (
            <button className="btn ghost" onClick={onRerunOnboarding} disabled={saving}>
              重新运行引导
            </button>
          )}
          {dirty && (
            <button className="btn ghost" onClick={() => setDraft(cleanSettings)} disabled={saving}>
              撤销
            </button>
          )}
          <button className="btn primary" onClick={save} disabled={!dirty || saving}>
            {saving ? '保存中…' : '保存'}
          </button>
        </div>
      </div>

      <div className="settings-layout">
        <nav className="settings-nav" aria-label="设置分类">
          {SECTION_GROUPS.map((group) => (
            <div className="settings-nav-group" key={group.name}>
              <div className="settings-nav-title">{group.name}</div>
              {group.items.map((s) => (
                <button
                  key={s.key}
                  className={section === s.key ? 'active' : ''}
                  aria-current={section === s.key ? 'page' : undefined}
                  onClick={() => setSection(s.key)}
                >
                  <span className="settings-nav-icon" aria-hidden="true">
                    {SETTINGS_ICONS[s.key]}
                  </span>
                  <span className="settings-nav-label">{s.label}</span>
                </button>
              ))}
            </div>
          ))}
        </nav>

        <div className="settings-body">
          {section === 'service' && (
            <>
              <ServiceSection
                health={health}
                system={system}
                online={daemonOnline}
                toast={toast}
              />
              {inShell() && (
                <AppUpdateCard
                  health={health}
                  online={daemonOnline}
                  updater={updater}
                  autoCheck={draft.updater?.autoCheck !== false}
                  onToggleAutoCheck={toggleAutoCheck}
                  toast={toast}
                />
              )}
            </>
          )}
          {section === 'engines' && (
            <>
              <EnginesSection
                health={health}
                onReloadHealth={onReloadHealth}
                onPickSection={(key) => setSection(key)}
                toast={toast}
              />
              <KernelSection health={health} toast={toast} transfer={transfer} />
            </>
          )}
          {section === 'download' && (
            <DownloadSection draft={draft} patch={patch} onPickDir={() => setDirOpen(true)} />
          )}
          {section === 'p2p' && <P2PSection draft={draft} patch={patch} saveTick={savedTick} toast={toast} />}
          {section === 'advanced' && <AdvancedSection draft={draft} patch={patch} />}
          {section === 'network' && <NetworkSection draft={draft} patch={patch} />}
          {section === 'merge' && (
            <MergeSection
              draft={draft}
              patch={patch}
              onSave={onSave}
              health={health}
              system={system}
              onReloadSystem={onReloadSystem}
              onReloadHealth={onReloadHealth}
              toast={toast}
              transfer={transfer}
            />
          )}
          {section === 'storage' && (
            <StorageSection
              draft={draft}
              patch={patch}
              system={system}
              onReload={onReloadSystem}
              toast={toast}
            />
          )}
          {section === 'appearance' && <AppearanceSection />}
        </div>
      </div>

      {dirOpen && (
        <DirPicker
          initial={draft.storage.defaultSaveDir || system?.dataDir}
          onClose={() => setDirOpen(false)}
          onPick={(p) => {
            patch({ storage: { ...draft.storage, defaultSaveDir: p } })
            setDirOpen(false)
          }}
        />
      )}
    </div>
  )
}

/* ---------------- 外观 ---------------- */

const THEME_OPTIONS: {
  value: ThemeMode
  label: string
  desc: string
  preview: 'system' | 'light' | 'dark'
}[] = [
  { value: 'system', label: '跟随系统', desc: '随 macOS 外观自动切换', preview: 'system' },
  { value: 'light', label: '浅色', desc: '明亮的浅色工作区', preview: 'light' },
  { value: 'dark', label: '深色', desc: '低亮度深色界面，适合夜间', preview: 'dark' },
]

function AppearanceSection() {
  const { mode, setMode } = useTheme()

  return (
    <section className="card">
      <div className="card-head">
        <div>
          <h2>外观</h2>
          <p className="muted small">
            选择界面主题。外观设置立即生效并保存在本机，不需要点右上角「保存」。
          </p>
        </div>
      </div>

      <div className="theme-options" role="radiogroup" aria-label="界面主题">
        {THEME_OPTIONS.map((opt) => {
          const active = mode === opt.value
          return (
            <button
              key={opt.value}
              type="button"
              role="radio"
              aria-checked={active}
              className={`theme-option${active ? ' active' : ''}`}
              onClick={() => setMode(opt.value)}
            >
              <span className={`theme-preview ${opt.preview}`} aria-hidden="true">
                <span className="theme-preview-side" />
                <span className="theme-preview-main">
                  <span className="theme-preview-bar" />
                  <span className="theme-preview-card" />
                  <span className="theme-preview-card short" />
                </span>
              </span>
              <span className="theme-option-text">
                <strong>
                  {opt.label}
                  {active && (
                    <span className="theme-check" aria-hidden="true">
                      <svg width="11" height="11" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.9">
                        <path d="M2.5 6.4 5 8.9l4.5-5.2" strokeLinecap="round" strokeLinejoin="round" />
                      </svg>
                    </span>
                  )}
                </strong>
                <small>{opt.desc}</small>
              </span>
            </button>
          )
        })}
      </div>

      <div className="hint" style={{ marginTop: 14 }}>
        深色模式同样适用于在线播放弹窗与独立播放窗口；如果系统启用了「减弱动态效果」，界面动效会自动关闭。
      </div>
    </section>
  )
}

/* ---------------- 引擎与引导 ---------------- */

function EnginesSection({
  health,
  onReloadHealth,
  onPickSection,
  toast,
}: {
  health?: Health | null
  onReloadHealth?: () => void
  onPickSection: (section: Section) => void
  toast: (msg: string) => void
}) {
  const [info, setInfo] = useState<EngineStatusResponse | null>(null)
  const [loading, setLoading] = useState(false)
  const [action, setAction] = useState<'' | 'brew' | 'import'>('')
  const [error, setError] = useState('')
  const aria2InputRef = useRef<HTMLInputElement>(null)

  const reload = async () => {
    setLoading(true)
    try {
      setInfo(await api.engines())
      onReloadHealth?.()
    } catch (e) {
      setError((e as Error).message)
    } finally {
      setLoading(false)
    }
  }

  useEffect(() => {
    void reload()
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  const installBrew = async () => {
    setAction('brew')
    setError('')
    try {
      const r = await api.installAria2Brew()
      toast(r.alreadyInstalled ? 'aria2 已就绪' : `aria2 ${r.version || ''} 已通过 Homebrew 安装`)
      await reload()
    } catch (e) {
      setError((e as Error).message)
    } finally {
      setAction('')
    }
  }

  const importBinary = async (file: File) => {
    if (file.size > 96 * 1024 * 1024) {
      setError('文件过大（上限 96MB）')
      return
    }
    setAction('import')
    setError('')
    try {
      const base64 = await fileToBase64(file)
      const r = await api.importAria2(file.name, base64)
      toast(`已导入 aria2c ${r.version || ''}`)
      await reload()
    } catch (e) {
      setError((e as Error).message)
    } finally {
      setAction('')
    }
  }

  const kernelReady = info?.kernel.ready ?? !!health?.kernel.version
  const ffmpegReady = info?.ffmpeg.ready ?? !!health?.ffmpeg?.path
  const aria2 = info?.aria2
  const aria2Ready = aria2?.ready ?? !!health?.aria2?.available
  const brewAvailable = info?.brew.available ?? false

  return (
    <section className="card">
      <div className="card-head">
        <div>
          <h2>下载引擎</h2>
          <p className="muted small">
            拾流按任务类型使用不同引擎；这里统一检查并补齐缺失的组件，流媒体内核的版本管理在下方。
          </p>
        </div>
        <button className="btn ghost small" onClick={() => void reload()} disabled={loading}>
          {loading ? '检测中…' : '重新检测'}
        </button>
      </div>

      {error && (
        <p className="notice small" style={{ marginBottom: 12 }}>
          {error}
        </p>
      )}

      <div className="engine-list">
        <div className="engine-item">
          <div className="engine-head">
            <div>
              <strong>流媒体内核 N_m3u8DL-RE</strong>
              <div className="faint small">m3u8 / MPD 解析、选流、混流与边下边播</div>
            </div>
            <span className={`chip ${kernelReady ? 'ok' : 'warn'}`}>
              {kernelReady ? health?.kernel.version?.split('+')[0] || '已就绪' : '未安装'}
            </span>
          </div>
          {!kernelReady && (
            <div className="engine-actions">
              <span className="faint small">在下方「流媒体内核」卡片一键安装或切换版本</span>
              <button
                className="btn small"
                onClick={() =>
                  document
                    .getElementById('kernel-card')
                    ?.scrollIntoView({ behavior: 'smooth', block: 'start' })
                }
              >
                跳转到内核安装
              </button>
            </div>
          )}
        </div>

        <div className="engine-item">
          <div className="engine-head">
            <div>
              <strong>ffmpeg</strong>
              <div className="faint small">音视频合并 / 混流（流媒体任务需要）</div>
            </div>
            <span className={`chip ${ffmpegReady ? 'ok' : 'warn'}`}>
              {ffmpegReady ? info?.ffmpeg.arch || health?.ffmpeg?.arch || '已就绪' : '未安装'}
            </span>
          </div>
          {!ffmpegReady && (
            <div className="engine-actions">
              <span className="faint small">在「合并与工具」页一键安装原生静态版</span>
              <button className="btn small" onClick={() => onPickSection('merge')}>
                前往安装 ffmpeg
              </button>
            </div>
          )}
        </div>

        <div className="engine-item">
          <div className="engine-head">
            <div>
              <strong>aria2（普通 HTTP / 磁力 BT / .torrent）</strong>
              <div className="faint small">
                {aria2Ready
                  ? `已就绪 · ${aria2?.version || health?.aria2?.version || '版本未知'}${
                      aria2?.running || health?.aria2?.running ? ' · 运行中' : ''
                    }${aria2?.path ? ` · ${aria2.path}` : ''}`
                  : '未找到 aria2c：可用 Homebrew 安装，或导入本机 aria2c 二进制'}
              </div>
            </div>
            <span className={`chip ${aria2Ready ? 'ok' : 'warn'}`}>
              {aria2Ready ? '已就绪' : '未安装'}
            </span>
          </div>
          <div className="engine-actions">
            {!aria2Ready && brewAvailable && (
              <button
                className="btn primary small"
                disabled={action !== ''}
                onClick={() => void installBrew()}
              >
                {action === 'brew' ? 'Homebrew 安装中…' : '用 Homebrew 安装 aria2'}
              </button>
            )}
            <button
              className="btn small"
              disabled={action !== ''}
              onClick={() => aria2InputRef.current?.click()}
            >
              {action === 'import' ? '导入中…' : aria2Ready ? '更换 aria2c 二进制' : '导入 aria2c 二进制'}
            </button>
            <input
              ref={aria2InputRef}
              type="file"
              style={{ display: 'none' }}
              onChange={(e) => {
                const file = e.target.files?.[0]
                e.target.value = ''
                if (file) void importBinary(file)
              }}
            />
          </div>
          {!aria2Ready && (
            <div className="hint" style={{ marginTop: 8 }}>
              {brewAvailable ? (
                <>
                  也可在终端执行 <code>brew install aria2</code>，或把可执行文件放到{' '}
                  <code>{aria2?.managedPath || '<数据目录>/bin/aria2c'}</code>。
                </>
              ) : (
                <>
                  未检测到 Homebrew：请先安装 Homebrew，或下载/编译 aria2c 后通过「导入 aria2c 二进制」放到{' '}
                  <code>{aria2?.managedPath || '<数据目录>/bin/aria2c'}</code>。
                </>
              )}
            </div>
          )}
        </div>

      </div>
    </section>
  )
}

/* ---------------- 服务（daemon 状态与重启） ---------------- */

function fmtUptime(secs?: number | null): string {
  if (!secs || secs <= 0) return '—'
  const h = Math.floor(secs / 3600)
  const m = Math.floor((secs % 3600) / 60)
  const s = Math.floor(secs % 60)
  if (h > 0) return `${h} 小时 ${m} 分`
  if (m > 0) return `${m} 分 ${s} 秒`
  return `${s} 秒`
}

function ServiceSection({
  health,
  system,
  online,
  toast,
}: {
  health?: Health | null
  system?: SystemInfo | null
  online: boolean
  toast: (msg: string) => void
}) {
  const [restarting, setRestarting] = useState(false)
  const inShell =
    typeof window !== 'undefined' &&
    (window as unknown as { __nm3Shell?: boolean }).__nm3Shell === true

  const restart = async () => {
    if (!inShell) return
    if (
      !window.confirm(
        '重启会中断正在进行的下载（进度与续传信息保留，重启后可继续）。确定重启 daemon 吗？',
      )
    ) {
      return
    }
    setRestarting(true)
    try {
      // 主通道：自定义 scheme，由壳执行 stop → 重新拉起 sidecar → 导航到新地址
      await fetch('nm3u8dl-shell://localhost/restart')
    } catch {
      // 备用通道：导航信号，由壳的 on_navigation 拦截
      location.href = 'nm3u8dl-shell://restart'
    }
    // 正常情况下壳会把窗口导航到新地址（页面随之刷新）；走到这里说明重启没完成。
    window.setTimeout(() => {
      setRestarting(false)
      toast('重启似乎没有完成，请完全退出应用后重新打开')
    }, 10000)
  }

  return (
    <section className="card">
      <h2>守护进程服务</h2>

      <div className="row" style={{ marginBottom: 12 }}>
        <span className={`chip ${online ? 'ok' : 'err'}`}>{online ? '在线' : '离线'}</span>
        {online ? (
          <span className="muted small">已运行 {fmtUptime(health?.uptimeSecs)}</span>
        ) : (
          <span className="muted small">daemon 没有响应，正在每 5 秒重试…</span>
        )}
      </div>

      <div className="kv">
        <span>服务版本</span>
        <code>{health?.version || '—'}</code>
      </div>
      <div className="kv">
        <span>流媒体内核</span>
        <code>{health?.kernel.version?.split('+')[0] || '未就绪'}</code>
      </div>
      <div className="kv">
        <span>aria2（HTTP / BT）</span>
        <code title={health?.aria2?.path || ''}>
          {health?.aria2?.available
            ? `已就绪 ${health.aria2.version || ''}${health.aria2.running ? ' · 运行中' : ''}`
            : '未找到 aria2c'}
        </code>
      </div>
      <div className="kv">
        <span>数据目录</span>
        <code>{system?.dataDir || '—'}</code>
      </div>

      <div className="row" style={{ marginTop: 14, gap: 8 }}>
        <button
          className="btn danger"
          disabled={!inShell || restarting}
          onClick={() => void restart()}
        >
          {restarting ? '重启中…' : '重启服务'}
        </button>
        <span className="faint small">
          {inShell
            ? '正在下载的任务会被中断，重启完成后可继续'
            : '仅桌面应用内可用；浏览器模式下请手动重启 daemon 进程'}
        </span>
      </div>
    </section>
  )
}

/* ---------------- 应用更新（仅 Tauri 壳内显示） ---------------- */

function AppUpdateCard({
  health,
  online,
  updater,
  autoCheck,
  onToggleAutoCheck,
  toast,
}: {
  health?: Health | null
  online: boolean
  updater: Updater
  autoCheck: boolean
  onToggleAutoCheck: (v: boolean) => Promise<void>
  toast: (msg: string) => void
}) {
  const st = updater.state
  const busy =
    st.phase === 'checking' || st.phase === 'downloading' || st.phase === 'ready'

  return (
    <section className="card" style={{ marginTop: 16 }}>
      <h2>应用更新</h2>

      <div className="kv">
        <span>当前版本</span>
        <div className="row" style={{ gap: 8 }}>
          <code>{health?.version || '—'}</code>
          {st.phase === 'idle' && st.upToDate && <span className="chip ok">已是最新</span>}
          {st.phase === 'available' && <span className="chip warn">有新版本</span>}
        </div>
      </div>

      <label className="radio-row" style={{ marginTop: 12 }}>
        <input
          type="checkbox"
          checked={autoCheck}
          onChange={(e) => void onToggleAutoCheck(e.target.checked)}
        />
        <span>
          <strong>自动检查更新</strong>
          <span className="muted small"> · 启动时后台检查一次，有新版本才轻提示</span>
        </span>
      </label>

      <div className="row" style={{ marginTop: 14, gap: 10 }}>
        <button
          className="btn"
          disabled={!online || busy}
          onClick={() => {
            updater
              .check()
              .then((info) => {
                if (!info) toast('已是最新版本')
              })
              .catch((e) => toast(`检查更新失败：${(e as Error).message}`))
          }}
        >
          {st.phase === 'checking' ? '检查中…' : '检查更新'}
        </button>
        <a className="link small" href={RELEASES_PAGE_URL} target="_blank" rel="noreferrer">
          前往下载页
        </a>
        {!online && <span className="faint small">daemon 离线，暂不可操作</span>}
      </div>

      {st.phase === 'available' && (
        <div style={{ marginTop: 12 }}>
          <p className="notice">
            发现新版本 <strong>v{st.info.version}</strong>（当前 v{st.info.currentVersion}）
          </p>
          {st.info.notes && (
            <div className="muted small" style={{ whiteSpace: 'pre-wrap', marginTop: 6 }}>
              {st.info.notes}
            </div>
          )}
          <div className="row" style={{ marginTop: 10, gap: 8 }}>
            <button
              className="btn primary"
              disabled={!online}
              onClick={() => void updater.install().catch((e) => toast(`安装失败：${(e as Error).message}`))}
            >
              下载并安装
            </button>
            <span className="faint small">下载完成后会提示重启应用</span>
          </div>
        </div>
      )}

      {st.phase === 'downloading' && (
        <div className="transfer" style={{ marginTop: 12 }}>
          <div className={`bar${st.progress.percent < 0 ? ' indeterminate' : ''}`}>
            {st.progress.percent >= 0 && <i style={{ width: `${st.progress.percent}%` }} />}
          </div>
          <span className="faint small">
            {st.progress.percent >= 0
              ? `${st.progress.percent.toFixed(0)}% · `
              : ''}
            {st.progress.downloaded > 0
              ? `${humanBytes(st.progress.downloaded)}${st.progress.total ? ` / ${humanBytes(st.progress.total)}` : ''} · `
              : ''}
            {st.progress.speed > 0 ? `${humanBytes(st.progress.speed)}/s` : '下载中…'}
          </span>
        </div>
      )}

      {st.phase === 'ready' && (
        <p className="notice ok" style={{ marginTop: 12 }}>
          已更新到 v{st.info.version}，重启应用后生效。
        </p>
      )}

      {st.phase === 'error' && (
        <p className="notice" style={{ marginTop: 12 }}>
          更新失败：{st.message}
          <br />
          <span className="muted small">
            可稍后重试，或前往{' '}
            <a className="link" href={RELEASES_PAGE_URL} target="_blank" rel="noreferrer">
              下载页
            </a>{' '}
            手动获取最新版本。
          </span>
        </p>
      )}
    </section>
  )
}

/* ---------------- 下载 ---------------- */
function DownloadSection({
  draft,
  patch,
  onPickDir,
}: {
  draft: Settings
  patch: (p: Partial<Settings>) => void
  onPickDir: () => void
}) {
  const jobs = draft.jobs
  const setJobs = (p: Partial<Settings['jobs']>) => patch({ jobs: { ...jobs, ...p } })

  return (
    <section className="card">
      <h2>下载调度</h2>
      <div className="form-grid">
        <div className="form-field">
          <label>同时下载</label>
          <div className="row">
            <input
              type="number"
              min={1}
              max={8}
              style={{ width: 96 }}
              value={jobs.maxConcurrent}
              onChange={(e) => setJobs({ maxConcurrent: Math.max(1, Number(e.target.value) || 1) })}
            />
            <span className="muted small">个任务，超出的排队</span>
          </div>
        </div>
        <div className="form-field">
          <label>单任务线程</label>
          <div className="row">
            <input
              type="number"
              min={1}
              max={32}
              style={{ width: 96 }}
              value={jobs.threads}
              onChange={(e) => setJobs({ threads: Math.max(1, Number(e.target.value) || 1) })}
            />
            <span className="muted small">总连接数 ≈ 并发 × 线程</span>
          </div>
        </div>
        <div className="form-field full">
          <label>默认保存目录</label>
          <div className="row">
            <input
              className="grow"
              placeholder="留空则用 ~/Movies"
              value={draft.storage.defaultSaveDir}
              onChange={(e) =>
                patch({ storage: { ...draft.storage, defaultSaveDir: e.target.value } })
              }
            />
            <button className="btn" onClick={onPickDir}>
              选择
            </button>
          </div>
          <div className="hint">
            没有最近下载记录时，新建任务预填这个目录；单次下载仍可手动更换
          </div>
        </div>
      </div>

      <label className="radio-row" style={{ marginTop: 16 }}>
        <input
          type="checkbox"
          checked={jobs.autoResume}
          onChange={(e) => setJobs({ autoResume: e.target.checked })}
        />
        <span>
          <strong>启动时自动续传</strong>
          <span className="muted small"> · 打开后 daemon 启动会把未完成任务重新排队</span>
        </span>
      </label>
    </section>
  )
}

/* ---------------- P2P / BT ---------------- */
function fmtTrackerTime(ms?: number | null): string {
  if (!ms) return '尚未更新'
  const d = new Date(ms)
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`
}

function P2PSection({
  draft,
  patch,
  saveTick = 0,
  toast,
}: {
  draft: Settings
  patch: (p: Partial<Settings>) => void
  saveTick?: number
  toast: (msg: string) => void
}) {
  const p2p = draft.p2p
  const setP2p = (p: Partial<P2POptions>) => patch({ p2p: { ...p2p, ...p } })
  const [trackerStatus, setTrackerStatus] = useState<TrackerStatusResponse | null>(null)
  const [trackerLoading, setTrackerLoading] = useState(false)
  const [trackerRefreshing, setTrackerRefreshing] = useState(false)
  const [trackerError, setTrackerError] = useState('')

  const loadTrackerStatus = async () => {
    setTrackerLoading(true)
    try {
      setTrackerStatus(await api.trackersStatus())
      setTrackerError('')
    } catch (e) {
      setTrackerError((e as Error).message)
    } finally {
      setTrackerLoading(false)
    }
  }

  useEffect(() => {
    void loadTrackerStatus()
  }, [])

  // 保存设置后后台可能正在刷新订阅列表，稍后重新读取状态
  useEffect(() => {
    if (!saveTick) return
    let cancelled = false
    const reload = () => {
      if (!cancelled) void loadTrackerStatus()
    }
    const t1 = window.setTimeout(reload, 1200)
    const t2 = window.setTimeout(reload, 4200)
    return () => {
      cancelled = true
      window.clearTimeout(t1)
      window.clearTimeout(t2)
    }
  }, [saveTick])

  const refreshTrackers = async () => {
    setTrackerRefreshing(true)
    setTrackerError('')
    try {
      const r = await api.refreshTrackers()
      setTrackerStatus(r.status)
      if (r.ok) {
        toast(`Tracker 列表已更新：远程 ${r.status.remoteCount} 条，手动 ${r.status.manualCount} 条`)
      } else {
        const failed = r.status.sources.find((s) => !s.ok)
        toast(`Tracker 列表更新失败${failed?.error ? `：${failed.error}` : '（所有来源均不可用）'}`)
      }
    } catch (e) {
      const msg = (e as Error).message
      setTrackerError(msg)
      toast(msg)
    } finally {
      setTrackerRefreshing(false)
    }
  }

  return (
      <section className="card">
        <h2>P2P / BT（aria2 引擎）</h2>
        <p className="muted small">
          用于磁力 / BT 任务。P2P 网络可能暴露本机 IP；HTTP 代理不等于匿名代理，peer 流量不会走 HTTP 代理。
        </p>

        <label className="radio-row">
          <input type="checkbox" checked={p2p.enableDht} onChange={(e) => setP2p({ enableDht: e.target.checked })} />
          <span>
            <strong>启用 DHT</strong>
            <span className="muted small"> · 没有 Tracker 时也能找 peer</span>
          </span>
        </label>
        <label className="radio-row">
          <input type="checkbox" checked={p2p.enablePex} onChange={(e) => setP2p({ enablePex: e.target.checked })} />
          <span>
            <strong>启用 Peer Exchange（PEX）</strong>
            <span className="muted small"> · 从已连接 peer 交换节点信息</span>
          </span>
        </label>
        <label className="radio-row">
          <input type="checkbox" checked={p2p.enableLpd} onChange={(e) => setP2p({ enableLpd: e.target.checked })} />
          <span>
            <strong>启用局域网发现（LPD）</strong>
            <span className="muted small"> · 默认关闭</span>
          </span>
        </label>

        <div className="form-grid cols-3" style={{ marginTop: 18 }}>
          <div className="form-field">
            <label>最大 peer 数</label>
            <input
              type="number"
              min={1}
              max={500}
              value={p2p.maxPeers}
              onChange={(e) => setP2p({ maxPeers: Math.max(1, Math.min(500, Number(e.target.value) || 1)) })}
            />
          </div>
          <div className="form-field">
            <label>监听端口</label>
            <input
              type="number"
              min={0}
              max={65535}
              value={p2p.listenPort}
              onChange={(e) => setP2p({ listenPort: Math.max(0, Math.min(65535, Number(e.target.value) || 0)) })}
            />
            <div className="hint">0 为 aria2 默认端口段；修改后需重启 aria2</div>
          </div>
          <div className="form-field">
            <label>完成后做种（分钟）</label>
            <input
              type="number"
              min={0}
              max={10080}
              value={p2p.seedTime}
              onChange={(e) => setP2p({ seedTime: Math.max(0, Number(e.target.value) || 0) })}
            />
            <div className="hint">0 表示下载完成即停止做种</div>
          </div>
        </div>

        <div className="form-grid" style={{ marginTop: 16 }}>
          <div className="form-field">
            <label>全局下载限速（aria2）</label>
            <input
              placeholder="例如 5M、500K；留空不限速"
              value={p2p.downloadLimit}
              onChange={(e) => setP2p({ downloadLimit: e.target.value })}
            />
          </div>
          <div className="form-field">
            <label>全局上传限速</label>
            <input
              placeholder="例如 100K；留空不限速"
              value={p2p.uploadLimit}
              onChange={(e) => setP2p({ uploadLimit: e.target.value })}
            />
          </div>
        </div>

        <div className="p2p-trackers">
          <div className="form-field">
            <label htmlFor="p2p-trackers">自定义 Tracker 列表（手动）</label>
            <textarea
              id="p2p-trackers"
              className="headers-input"
              rows={4}
              spellCheck={false}
              placeholder={'每行一个 Tracker 地址，例如：\nudp://tracker.example.org:1337/announce\nhttp://tracker.example.org:80/announce'}
              value={(p2p.trackers || []).join('\n')}
              onChange={(e) => setP2p({ trackers: e.target.value.split('\n') })}
            />
            <div className="hint">
              固定 Tracker 列表：应用到之后新建的磁力 / .torrent 任务（通过 aria2 的{' '}
              <code>bt-tracker</code>），与种子自带 Tracker 及下方动态订阅列表合并去重。支持{' '}
              <code>udp://</code>、<code>http(s)://</code>、<code>ws(s)://</code>，最多 100 条；已有任务需重新添加后生效。
            </div>
          </div>
        </div>

        <div className="p2p-trackers">
          <div className="p2p-trackers-head">
            <div>
              <h3>动态 Tracker 列表（远程订阅）</h3>
              <p className="muted small">
                从远程纯文本列表定时拉取 Tracker 并缓存到本机；保存订阅地址后会立即拉取一次，新建 BT / 磁力任务前若已过期也会自动刷新。
              </p>
            </div>
            <button
              type="button"
              className="btn small"
              disabled={trackerRefreshing || trackerLoading || !(p2p.trackerUrls || []).some((u) => u.trim())}
              onClick={() => void refreshTrackers()}
            >
              {trackerRefreshing ? (
                <>
                  <span className="spinner" aria-hidden="true" />
                  更新中…
                </>
              ) : (
                '立即更新'
              )}
            </button>
          </div>

          <div className="form-grid">
            <div className="form-field full">
              <label htmlFor="p2p-tracker-urls">订阅地址</label>
              <textarea
                id="p2p-tracker-urls"
                className="headers-input"
                rows={3}
                spellCheck={false}
                placeholder={'每行一个 http(s) 文本地址，例如：\nhttps://example.org/trackers.txt'}
                value={(p2p.trackerUrls || []).join('\n')}
                onChange={(e) => setP2p({ trackerUrls: e.target.value.split('\n') })}
              />
              <div className="hint">
                每行一个地址，最多 10 个；文件内容为纯文本 Tracker 列表（按空白 / 逗号 / 分号分隔，空白行和无法识别的条目会被忽略）。修改订阅地址或间隔后请先点右上角「保存」，再点「立即更新」。
              </div>
            </div>
          </div>

          <div className="form-field" style={{ marginTop: 14, maxWidth: 240 }}>
            <label htmlFor="p2p-tracker-interval">自动更新间隔（小时）</label>
            <input
              id="p2p-tracker-interval"
              type="number"
              min={0}
              max={168}
              value={p2p.trackerUpdateIntervalHours}
              onChange={(e) =>
                setP2p({
                  trackerUpdateIntervalHours: Math.max(0, Math.min(168, Number(e.target.value) || 0)),
                })
              }
            />
            <div className="hint">
              0 表示不自动刷新（仅保存订阅地址或手动更新时拉取）；默认 24，最大 168 小时。
            </div>
          </div>

          <div className="tracker-status" aria-live="polite">
            <div className="tracker-status-head">
              <span className={`chip ${trackerStatus?.stale ? 'warn' : trackerStatus?.remoteCount ? 'ok' : ''}`}>
                {trackerStatus?.stale
                  ? '待更新订阅'
                  : trackerStatus?.remoteCount
                    ? '订阅已生效'
                    : '尚未拉取订阅'}
              </span>
              <span className="tracker-stat">
                手动 <b>{trackerStatus?.manualCount ?? 0}</b> 条
              </span>
              <span className="tracker-stat">
                远程 <b>{trackerStatus?.remoteCount ?? 0}</b> 条
              </span>
              <span className="tracker-stat muted">
                最后更新：{fmtTrackerTime(trackerStatus?.updatedAt)}
              </span>
            </div>

            {trackerError && <p className="notice err small" style={{ marginTop: 10 }}>{trackerError}</p>}

            {trackerStatus && trackerStatus.sources.length > 0 && (
              <ul className="tracker-sources">
                {trackerStatus.sources.map((src) => (
                  <li key={src.url} className={src.ok ? 'ok' : 'err'}>
                    <span className="tracker-source-dot" aria-hidden="true" />
                    <code className="tracker-source-url" title={src.url}>
                      {src.url}
                    </code>
                    <span className="tracker-source-result">
                      {src.ok ? `${src.count} 条` : src.error || '拉取失败'}
                    </span>
                  </li>
                ))}
              </ul>
            )}

            {trackerStatus && trackerStatus.urls.length > 0 && trackerStatus.sources.length === 0 && (
              <p className="hint" style={{ marginTop: 10 }}>
                已配置 {trackerStatus.urls.length} 个订阅地址，保存后会自动拉取；也可以点击「立即更新」。
              </p>
            )}

            {trackerStatus && trackerStatus.remoteCount > 0 && trackerStatus.sample.length > 0 && (
              <div className="tracker-sample">
                <span className="faint small">远程列表示例：</span>
                {trackerStatus.sample.slice(0, 4).map((t) => (
                  <code key={t} title={t}>
                    {t}
                  </code>
                ))}
                {trackerStatus.remoteCount > 4 && (
                  <span className="faint small">等 {trackerStatus.remoteCount} 条</span>
                )}
              </div>
            )}
          </div>
        </div>
      </section>

  )
}

/* ---------------- 高级参数 ---------------- */
function AdvancedSection({
  draft,
  patch,
}: {
  draft: Settings
  patch: (p: Partial<Settings>) => void
}) {
  const advanced = withAdvancedDefaults(draft.advanced)
  return (
    <section className="card">
      <h2>高级参数默认值</h2>
      <p className="muted small" style={{ marginBottom: 16 }}>
        作为新建任务的默认参数，对应 N_m3u8DL-RE 命令行选项；单个任务可在「高级设置」中临时覆盖。
      </p>
      <AdvancedFields
        value={advanced}
        onChange={(p) => patch({ advanced: { ...advanced, ...p } })}
      />
    </section>
  )
}

/* ---------------- 网络 ---------------- */
const MODES: { value: Settings['proxy']['mode']; label: string; hint: string }[] = [
  { value: 'system', label: '跟随系统代理', hint: '未命中规则时用 macOS 网络设置里的代理' },
  { value: 'direct', label: '全局直连', hint: '未命中规则的链接一律直连' },
  { value: 'custom', label: '全局自定义', hint: '未命中规则的链接统一走下面这个代理' },
]

function NetworkSection({
  draft,
  patch,
}: {
  draft: Settings
  patch: (p: Partial<Settings>) => void
}) {
  const proxy = draft.proxy
  const setProxy = (p: Partial<Settings['proxy']>) => patch({ proxy: { ...proxy, ...p } })
  const [testUrl, setTestUrl] = useState('')
  const [tested, setTested] = useState<ResolvedProxy | null>(null)

  const setRule = (i: number, p: Partial<Settings['rules'][number]>) =>
    patch({ rules: draft.rules.map((r, idx) => (idx === i ? { ...r, ...p } : r)) })

  return (
    <section className="card">
      <h2>兜底模式（规则优先）</h2>
      <div className="radio-col">
        {MODES.map((m) => (
          <label key={m.value} className="radio-row">
            <input
              type="radio"
              name="proxy-mode"
              checked={proxy.mode === m.value}
              onChange={() => setProxy({ mode: m.value })}
            />
            <span>
              <strong>{m.label}</strong>
              <span className="muted small"> · {m.hint}</span>
            </span>
          </label>
        ))}
      </div>
      {proxy.mode === 'custom' && (
        <input
          style={{ width: '100%', fontFamily: 'var(--font-mono, monospace)', fontSize: 12 }}
          placeholder="http://127.0.0.1:7890 或 socks5://127.0.0.1:1080"
          value={proxy.url}
          onChange={(e) => setProxy({ url: e.target.value })}
        />
      )}

      <h2 style={{ marginTop: 20 }}>域名规则（从上到下，先命中先用）</h2>
      <p className="muted small" style={{ marginTop: -6 }}>
        <code>youtube.com</code> 命中自身与子域，<code>*.googlevideo.com</code> 只命中子域；
        代理一栏可填 <code>direct</code> / <code>system</code> 或具体地址。
      </p>

      {draft.rules.length === 0 && (
        <p className="faint small">还没有规则，所有链接按兜底模式走。</p>
      )}
      {draft.rules.map((r, i) => (
        <div className="rule-row" key={i}>
          <input
            placeholder="youtube.com"
            value={r.match}
            onChange={(e) => setRule(i, { match: e.target.value })}
          />
          <input
            placeholder="http://127.0.0.1:7890 或 direct"
            value={r.proxy}
            onChange={(e) => setRule(i, { proxy: e.target.value })}
          />
          <button
            className="btn ghost"
            onClick={() => patch({ rules: draft.rules.filter((_, idx) => idx !== i) })}
            title="删除这条规则"
          >
            ×
          </button>
        </div>
      ))}
      <button
        className="link small"
        onClick={() => patch({ rules: [...draft.rules, { match: '', proxy: '' }] })}
      >
        + 添加规则
      </button>

      <h2 style={{ marginTop: 20 }}>试一下</h2>
      <div className="row">
        <input
          className="grow"
          placeholder="粘贴一条链接，看它最终走哪个代理（按已保存的设置计算）"
          value={testUrl}
          onChange={(e) => setTestUrl(e.target.value)}
          onKeyDown={async (e) => {
            if (e.key === 'Enter' && testUrl.trim()) {
              setTested(await api.resolveProxy(testUrl.trim()).catch(() => null))
            }
          }}
        />
        <button
          className="btn"
          onClick={async () => {
            if (testUrl.trim()) setTested(await api.resolveProxy(testUrl.trim()).catch(() => null))
          }}
        >
          测试
        </button>
      </div>
      {tested && (
        <p className="notice ok" style={{ marginTop: 10 }}>
          {tested.host} → <strong>{tested.label}</strong>
          {tested.matchedRule ? `（命中规则 ${tested.matchedRule}）` : '（按兜底模式）'}
        </p>
      )}
    </section>
  )
}

/* ---------------- 合并 ---------------- */
function MergeSection({
  draft,
  patch,
  health,
  system,
  onReloadSystem,
  onReloadHealth,
  toast,
  transfer,
  onSave,
}: {
  draft: Settings
  patch: (p: Partial<Settings>) => void
  health?: Health | null
  system?: SystemInfo | null
  onReloadSystem?: () => void
  onReloadHealth?: () => void
  transfer?: TransferState | null
  onSave?: (next: Settings) => Promise<void>
  toast: (msg: string) => void
}) {
  const [installing, setInstalling] = useState(false)
  const [sources, setSources] = useState<FfmpegSource[]>([])
  useEffect(() => {
    api
      .ffmpegSources()
      .then((r) => setSources(r.sources))
      .catch(() => {})
  }, [])
  const merge = draft.merge
  const setMerge = (p: Partial<Settings['merge']>) => patch({ merge: { ...merge, ...p } })
  const ff = health?.ffmpeg

  return (
    <section className="card">
      <h2>合并方式</h2>

      <div className="form-grid">
        <div className="form-field">
          <label>ffmpeg 输入</label>
          <select
            value={merge.useDemuxer ? 'demuxer' : 'auto'}
            onChange={(e) => setMerge({ useDemuxer: e.target.value === 'demuxer' })}
          >
            <option value="auto">默认（本机虚拟输入，推荐）</option>
            <option value="demuxer">concat 清单（逐段读取）</option>
          </select>
          <div className="hint">
            分片特别多又出现 <code>Too many open files</code> 时再切换
          </div>
        </div>

        <div className="form-field">
          <label>混流格式</label>
          <select
            value={merge.muxFormat}
            onChange={(e) => setMerge({ muxFormat: e.target.value as 'mp4' | 'mkv' | 'none' })}
          >
            <option value="mp4">mp4（默认）</option>
            <option value="mkv">mkv（兼容性更好）</option>
            <option value="none">不混流，只留合并结果</option>
          </select>
          <div className="hint">
            带 <code>timed_id3</code> 等数据轨的流，mp4 容器会失败，换 mkv 通常能过
          </div>
        </div>
      </div>

      <label className="radio-row" style={{ marginTop: 16 }}>
        <input
          type="checkbox"
          checked={merge.binaryMerge}
          onChange={(e) => setMerge({ binaryMerge: e.target.checked })}
        />
        <span>
          <strong>纯二进制拼接</strong>
          <span className="muted small"> · 完全不调 ffmpeg，仅适用于无加密 TS</span>
        </span>
      </label>

      <h2 style={{ marginTop: 20 }}>ffmpeg</h2>

      {(() => {
        const list = system?.ffmpegCandidates?.filter((c) => c.exists) ?? []
        if (list.length === 0) {
          return (
            <p className="notice">
              没找到可用的 ffmpeg，混流会失败。点下面的按钮装一个。
            </p>
          )
        }
        return (
          <div className="ff-list">
            {list.map((c) => (
              <div
                className={`ff-row${c.chosen ? ' chosen' : ''}`}
                key={c.path}
                title={c.path}
              >
                <span className="ff-mark">{c.chosen ? '●' : '○'}</span>
                <code className="ff-path">{shortPath(c.path)}</code>
                <span className="ff-tags">
                  {c.chosen && ffVersion(ff?.version) && (
                    <span className="ff-ver">{ffVersion(ff?.version)}</span>
                  )}
                  <span className={`ff-arch${c.native ? ' ok' : ' warn'}`}>
                    {c.arch ?? '?'}
                    {c.native ? '' : ' · Rosetta'}
                  </span>
                </span>
              </div>
            ))}
          </div>
        )
      })()}

      {ff?.needsRosetta && (
        <p className="hint warn">
          当前是 x86_64，走 Rosetta 翻译，混流会明显变慢。装一个原生版即可，装好立刻切换。
        </p>
      )}

      <div className="form-field" style={{ marginTop: 16 }}>
        <label>下载源</label>
        <div className="row wrap">
          <select
            value={draft.ffmpeg.source}
            onChange={async (e) => {
              // 选完即存：这个选项直接影响后续安装，不该还等一次手动保存
              const next = {
                ...draft,
                ffmpeg: { ...draft.ffmpeg, source: e.target.value },
              }
              patch({ ffmpeg: next.ffmpeg })
              try {
                await onSave?.(next)
                toast('下载源已保存')
              } catch (err) {
                toast((err as Error).message)
              }
            }}
          >
            {sources.map((src) => (
              <option value={src.id} key={src.id}>
                {src.label}
              </option>
            ))}
          </select>
          <button
            className={ff && !ff.needsRosetta ? 'btn' : 'btn primary'}
            disabled={installing}
            onClick={async () => {
              setInstalling(true)
              try {
                const cur = draft.ffmpeg
                const r = await api.installFfmpeg(cur.source, cur.customUrl)
                toast(
                  `已安装 ${r.arch ?? ''} ffmpeg${r.source ? `（${r.source}）` : ''}，` +
                    `${(r.sizeBytes / 1048576).toFixed(0)}MB`,
                )
                onReloadSystem?.()
                onReloadHealth?.()
              } catch (e) {
                toast((e as Error).message)
              } finally {
                setInstalling(false)
              }
            }}
          >
            {installing
              ? '下载中…'
              : !ff?.path
                ? '安装 ffmpeg'
                : ff.needsRosetta
                  ? '安装原生版'
                  : '重新安装'}
          </button>
        </div>
        <div className="hint">
          {!ff?.path ? '当前没有可用的 ffmpeg' : '失败自动换源，以 sha256 校验为准'}
        </div>
      </div>

      {draft.ffmpeg.source === 'custom' && (
        <input
          className="wide-input"
          style={{ marginTop: 12 }}
          placeholder="https://你的镜像/pypi 或完整 .whl 地址"
          value={draft.ffmpeg.customUrl}
          onChange={(e) => patch({ ffmpeg: { ...draft.ffmpeg, customUrl: e.target.value } })}
          onBlur={async () => {
            try {
              await onSave?.(draft)
              toast('自定义地址已保存')
            } catch (err) {
              toast((err as Error).message)
            }
          }}
        />
      )}

      {transfer?.scope === 'ffmpeg' && transfer.stage !== 'done' && (
        <div className="transfer">
          <div className="bar" style={{ marginBottom: 6 }}>
            <i style={{ width: `${transfer.percent}%` }} />
          </div>
          <span className="faint small">
            {transferLabel(transfer.stage)}{' '}
            {transfer.percent > 0 ? `${transfer.percent.toFixed(0)}%` : ''}
            {transfer.message ? ` · ${transfer.message}` : ''}
          </span>
        </div>
      )}
    </section>
  )
}

/* ---------------- 存储 ---------------- */
function StorageSection({
  draft,
  patch,
  system,
  onReload,
  toast,
}: {
  draft: Settings
  patch: (p: Partial<Settings>) => void
  system?: SystemInfo | null
  onReload: () => void
  toast: (msg: string) => void
}) {
  const [cleaning, setCleaning] = useState(false)
  const total = system ? system.usage.jobsBytes + system.usage.probesBytes : 0

  return (
    <section className="card">
      <h2>存储</h2>

      <div className="kv">
        <span>数据目录</span>
        <code>{system?.dataDir || '—'}</code>
      </div>
      <div className="kv">
        <span>临时文件</span>
        <code>{humanBytes(total)}</code>
      </div>
      <div className="kv">
        <span>文件句柄</span>
        <code>
          soft {system?.fdLimit.soft ?? '—'} / hard{' '}
          {system ? (system.fdLimit.hard > 1e15 ? 'unlimited' : system.fdLimit.hard) : '—'}
        </code>
      </div>

      <label className="radio-row" style={{ marginTop: 12 }}>
        <input
          type="checkbox"
          checked={draft.storage.cleanTmpOnDone}
          onChange={(e) =>
            patch({ storage: { ...draft.storage, cleanTmpOnDone: e.target.checked } })
          }
        />
        <span>
          <strong>完成后自动删除临时分片</strong>
          <span className="muted small">
            {' '}
            · 失败/取消的任务仍会保留，方便续传
          </span>
        </span>
      </label>

      <div className="row" style={{ marginTop: 14, gap: 8 }}>
        <button
          className="btn"
          onClick={() => system && api.reveal(system.dataDir).catch((e) => toast(e.message))}
          disabled={!system}
        >
          在 Finder 中打开
        </button>
        <button
          className="btn"
          disabled={cleaning || !system}
          onClick={async () => {
            setCleaning(true)
            try {
              const r = await api.cleanTmp()
              const skip = [
                r.skippedActive > 0 ? `${r.skippedActive} 个运行中任务` : '',
                (r.skippedProbes ?? 0) > 0 ? `${r.skippedProbes} 份在用解析缓存` : '',
              ]
                .filter(Boolean)
                .join('、')
              toast(
                `已清理 ${r.removedJobs} 个任务 + ${r.probesRemoved} 份解析缓存，` +
                  `释放 ${humanBytes(r.freedBytes)}` +
                  (skip ? `（跳过 ${skip}）` : ''),
              )
              onReload()
            } catch (e) {
              toast((e as Error).message)
            } finally {
              setCleaning(false)
            }
          }}
        >
          {cleaning ? '清理中…' : '清理全部临时文件'}
        </button>
        <button
          onClick={async () => {
            try {
              const r = await api.cleanLogs()
              toast(
                r.jobs > 0
                  ? `已清空 ${r.jobs} 个任务的 ${r.linesCleared} 条日志`
                  : '没有需要清理的日志',
              )
              onReload()
            } catch (e) {
              toast((e as Error).message)
            }
          }}
        >
          清理日志
        </button>
      </div>

      <div className="hint" style={{ marginTop: 8 }}>
        <strong>临时文件</strong>：所有任务的 tmp 与解析缓存，跳过正在运行的任务、
        正在解析或被运行中任务占用的缓存（避免删掉正在写入的分片）。
        <br />
        <strong>日志</strong>：清空各任务的日志记录（存在 job.json 里），不影响产物、临时分片和续传。
      </div>
    </section>
  )
}

/* ---------------- 内核 ---------------- */
function KernelSection({
  health,
  toast,
  transfer,
}: {
  health?: Health | null
  toast: (msg: string) => void
  transfer?: TransferState | null
}) {
  const [info, setInfo] = useState<KernelList | null>(null)
  const [release, setRelease] = useState<ReleaseInfo | null>(null)
  const [updateAvailable, setUpdateAvailable] = useState(false)
  const [checking, setChecking] = useState(false)
  const [installing, setInstalling] = useState(false)
  const [message, setMessage] = useState('')

  const load = () => api.kernels().then(setInfo).catch((e) => setMessage(e.message))
  useEffect(() => {
    load()
  }, [])

  return (
    <section className="card" id="kernel-card">
      <h2>流媒体内核（N_m3u8DL-RE）</h2>

      <div className="kv">
        <span>当前版本</span>
        <code>{health?.kernel.version || info?.active.version || '未就绪'}</code>
      </div>
      <div className="kv">
        <span>来源仓库</span>
        <code>{info?.repo || 'https://github.com/nilaoda/N_m3u8DL-RE'}</code>
      </div>
      <div className="kv">
        <span>架构</span>
        <code>{info?.rid}</code>
      </div>
      <div className="kv">
        <span>安装目录</span>
        <code>{info?.kernelsDir}</code>
      </div>

      {message && <p className="notice" style={{ marginTop: 10 }}>{message}</p>}

      <div className="row" style={{ marginTop: 14, gap: 8 }}>
        <button
          className="btn"
          disabled={checking}
          onClick={async () => {
            setChecking(true)
            setMessage('')
            try {
              const r = await api.checkKernel()
              setRelease(r.release || null)
              setUpdateAvailable(r.updateAvailable)
              setMessage(
                r.updateAvailable
                  ? `发现新版本 ${r.release?.tag}`
                  : r.release
                    ? `已是最新（${r.current}）`
                    : '没有找到匹配本机架构的版本',
              )
            } catch (e) {
              setMessage((e as Error).message)
            } finally {
              setChecking(false)
            }
          }}
        >
          {checking ? '检查中…' : '检查更新'}
        </button>
        <button
          className="btn primary"
          disabled={!release || installing || !updateAvailable}
          onClick={async () => {
            if (!release) return
            setInstalling(true)
            setMessage('正在从 GitHub 下载并校验 sha256…')
            try {
              const r = await api.installKernel(release)
              setMessage(`已安装并切换到 ${r.version}`)
              await load()
              toast('内核已更新')
            } catch (e) {
              setMessage((e as Error).message)
            } finally {
              setInstalling(false)
            }
          }}
        >
          {installing ? '安装中…' : '安装并切换'}
        </button>
      </div>

      {transfer?.scope === 'kernel' && transfer.stage !== 'done' && (
        <div className="transfer">
          <div className="bar" style={{ marginBottom: 6 }}>
            <i style={{ width: `${transfer.percent}%` }} />
          </div>
          <span className="faint small">
            {transferLabel(transfer.stage)}{' '}
            {transfer.percent > 0 ? `${transfer.percent.toFixed(0)}%` : ''}
            {transfer.message ? ` · ${transfer.message}` : ''}
          </span>
        </div>
      )}

      {release && (
        <div className="kv" style={{ marginTop: 10 }}>
          <span>最新资产</span>
          <code>
            {release.assetName} · {humanBytes(release.size)}
            {release.digest ? ' · 有 sha256' : ''}
          </code>
        </div>
      )}

      <h2 style={{ marginTop: 20 }}>已安装版本</h2>
      {info && info.installed.length === 0 && (
        <p className="faint small">
          还没有通过本应用安装过内核。可以用启动参数 <code>--kernel</code> 指定现有二进制，
          或点上面的「安装并切换」。
        </p>
      )}
      {info?.installed.map((k) => (
        <div className="kv" key={k.version}>
          <span>{k.version === info.current ? '使用中' : ''}</span>
          <div className="row" style={{ justifyContent: 'space-between' }}>
            <code>{k.version}</code>
            <div className="row">
              <span className="faint small">{humanBytes(k.size)}</span>
              {k.version !== info.current && (
                <button
                  className="link small"
                  onClick={async () => {
                    try {
                      await api.activateKernel(k.version)
                      await load()
                      setMessage(`已切换到 ${k.version}`)
                    } catch (e) {
                      setMessage((e as Error).message)
                    }
                  }}
                >
                  切换
                </button>
              )}
            </div>
          </div>
        </div>
      ))}
    </section>
  )
}
