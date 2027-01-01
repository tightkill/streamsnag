import { useEffect, useRef, useState } from 'react'
import { api, fileToBase64 } from '../api'
import type { EngineStatusResponse, FfmpegSource, Health, OnboardingStatus, Settings } from '../types'
import { DirPicker } from '../components/DirPicker'
import { Modal } from '../components/Modal'

interface TransferState {
  scope: 'ffmpeg' | 'kernel'
  stage: string
  percent: number
  message?: string
}

interface Props {
  status: OnboardingStatus
  settings: Settings
  health: Health | null
  transfer: TransferState | null
  onSaveSettings: (next: Settings) => Promise<void>
  /** 重新拉取引导状态 / health / settings */
  onChanged: () => void
  /** 完成或跳过后关闭弹窗 */
  onDismiss: () => void
  toast: (msg: string) => void
}

const LABELS = ['欢迎', '依赖检查', '保存目录', '完成']

function stageLabel(stage: string): string {
  switch (stage) {
    case 'resolving':
      return '获取版本信息'
    case 'downloading':
      return '下载中'
    case 'verifying':
      return '校验中'
    case 'extracting':
      return '解压中'
    case 'done':
      return '完成'
    case 'failed':
      return '失败'
    default:
      return stage
  }
}

/** 首次启动向导：依赖检测 → 下载内核/ffmpeg → 保存目录 → 完成。 */
export function OnboardingView({
  status,
  settings,
  health,
  transfer,
  onSaveSettings,
  onChanged,
  onDismiss,
  toast,
}: Props) {
  const [step, setStep] = useState(0)
  const [busy, setBusy] = useState<'kernel' | 'ffmpeg' | 'aria2' | null>(null)
  const [error, setError] = useState('')
  const [sources, setSources] = useState<FfmpegSource[]>([])
  const [customUrl, setCustomUrl] = useState(settings.ffmpeg.customUrl || '')
  const [dirOpen, setDirOpen] = useState(false)
  const [engineInfo, setEngineInfo] = useState<EngineStatusResponse | null>(null)
  const [aria2Action, setAria2Action] = useState<'' | 'brew' | 'import'>('')
  const aria2InputRef = useRef<HTMLInputElement>(null)

  const reloadEngines = () => {
    api.engines().then(setEngineInfo).catch(() => {})
  }

  useEffect(() => {
    api.ffmpegSources().then((r) => setSources(r.sources)).catch(() => {})
    void reloadEngines()
  }, [])

  const refresh = () => {
    onChanged()
    void reloadEngines()
  }

  const finish = async (action: 'complete' | 'skip') => {
    try {
      await api.setOnboarding(action)
      onDismiss()
    } catch (e) {
      setError((e as Error).message)
    }
  }

  const installKernel = async () => {
    setBusy('kernel')
    setError('')
    try {
      await api.installKernel()
      toast('内核已安装并启用')
      refresh()
    } catch (e) {
      setError((e as Error).message)
    } finally {
      setBusy(null)
    }
  }

  const installFfmpeg = async () => {
    setBusy('ffmpeg')
    setError('')
    try {
      await api.installFfmpeg(settings.ffmpeg.source, customUrl)
      toast('ffmpeg 已安装并启用')
      refresh()
    } catch (e) {
      setError((e as Error).message)
    } finally {
      setBusy(null)
    }
  }

  const installAria2Brew = async () => {
    setBusy('aria2')
    setAria2Action('brew')
    setError('')
    try {
      const r = await api.installAria2Brew()
      toast(r.alreadyInstalled ? 'aria2 已就绪' : `aria2 ${r.version || ''} 已通过 Homebrew 安装`)
      refresh()
    } catch (e) {
      setError((e as Error).message)
    } finally {
      setBusy(null)
      setAria2Action('')
    }
  }

  const importAria2 = async (file: File) => {
    if (file.size > 96 * 1024 * 1024) {
      setError('文件过大（上限 96MB）')
      return
    }
    setBusy('aria2')
    setAria2Action('import')
    setError('')
    try {
      const base64 = await fileToBase64(file)
      const r = await api.importAria2(file.name, base64)
      toast(`已导入 aria2c ${r.version || ''}`)
      refresh()
    } catch (e) {
      setError((e as Error).message)
    } finally {
      setBusy(null)
      setAria2Action('')
    }
  }

  const changeSource = async (source: string) => {
    const next: Settings = { ...settings, ffmpeg: { ...settings.ffmpeg, source } }
    try {
      await onSaveSettings(next)
      toast('下载源已保存')
    } catch (e) {
      setError((e as Error).message)
    }
  }

  const saveCustomUrl = async () => {
    if (customUrl === settings.ffmpeg.customUrl) return
    try {
      await onSaveSettings({
        ...settings,
        ffmpeg: { ...settings.ffmpeg, customUrl },
      })
      toast('自定义地址已保存')
    } catch (e) {
      setError((e as Error).message)
    }
  }

  const pickDir = async (path: string) => {
    setDirOpen(false)
    setError('')
    try {
      await onSaveSettings({
        ...settings,
        storage: { ...settings.storage, defaultSaveDir: path },
      })
      refresh()
    } catch (e) {
      setError((e as Error).message)
    }
  }

  const useDefaultDir = async () => {
    setError('')
    try {
      await api.prepareSaveDir()
      refresh()
      toast('已创建并使用默认保存目录')
    } catch (e) {
      setError((e as Error).message)
    }
  }

  const { kernel, ffmpeg, aria2, saveDir } = status.steps
  const progress =
    transfer && busy === transfer.scope && transfer.stage !== 'done' ? transfer : null

  return (
    <Modal
      title="首次使用引导"
      className="onboard-modal"
      onClose={() => !busy && void finish('skip')}
      footer={
        <>
          <button className="btn ghost" disabled={!!busy} onClick={() => void finish('skip')}>
            跳过引导
          </button>
          <div className="row" style={{ gap: 8, marginLeft: 'auto' }}>
            {step > 0 && (
              <button className="btn" disabled={!!busy} onClick={() => setStep(step - 1)}>
                上一步
              </button>
            )}
            {step < LABELS.length - 1 ? (
              <button className="btn primary" disabled={!!busy} onClick={() => setStep(step + 1)}>
                下一步
              </button>
            ) : (
              <button
                className="btn primary"
                disabled={!!busy}
                onClick={() => void finish('complete')}
              >
                开始使用
              </button>
            )}
          </div>
        </>
      }
    >
      <div className="onboard-steps">
        {LABELS.map((label, i) => (
          <span key={label} className={`onboard-step${i === step ? ' active' : ''}${i < step ? ' passed' : ''}`}>
            <b>{i + 1}</b> {label}
          </span>
        ))}
      </div>

      {error && <p className="error">{error}</p>}

      {step === 0 && (
        <div className="onboard-page">
          <h2>欢迎使用拾流（StreamSnag）</h2>
          <p>
            这是一个本地下载器：流媒体用 N_m3u8DL-RE，普通 HTTP / 磁力 BT / .torrent
            用 aria2。第一次使用前，我们会帮你检查各引擎、ffmpeg 和默认保存目录。
          </p>
          <ul className="onboard-list">
            <li>N_m3u8DL-RE 负责流媒体解析和下载，ffmpeg 负责把音视频合并成 mp4</li>
            <li>普通 HTTP 与磁力/BT 由 aria2c 完成</li>
            <li>缺什么就装什么，下载过程都有进度显示，失败可以重试</li>
            <li>不想配置也可以跳过，之后在「设置」顶部随时重新运行引导</li>
          </ul>
        </div>
      )}

      {step === 1 && (
        <div className="onboard-page">
          <h2>检查并补齐依赖</h2>
          <p className="muted small">下载走 WebSocket 进度事件，和设置页里的安装是同一套逻辑。</p>

          <div className="onboard-row">
            <span className={`onboard-mark ${kernel.ready ? 'ok' : 'warn'}`}>
              {kernel.ready ? '✓' : '!'}
            </span>
            <div className="onboard-info">
              <strong>下载内核 N_m3u8DL-RE</strong>
              <div className="faint small">
                {kernel.ready
                  ? `已就绪 · ${kernel.version || '版本未知'}`
                  : '未安装，点右侧按钮从 GitHub 下载并校验 sha256'}
              </div>
            </div>
            {!kernel.ready && (
              <button className="btn primary small" disabled={!!busy} onClick={() => void installKernel()}>
                一键安装
              </button>
            )}
          </div>

          <div className="onboard-row">
            <span className={`onboard-mark ${aria2.ready ? 'ok' : 'warn'}`}>
              {aria2.ready ? '✓' : '!'}
            </span>
            <div className="onboard-info">
              <strong>aria2c（普通 HTTP / 磁力 BT / .torrent）</strong>
              <div className="faint small">
                {aria2.ready
                  ? `已就绪 · ${aria2.version || '版本未知'}${aria2.running ? ' · 运行中' : ''}`
                  : '未找到：可用 Homebrew 一键安装，或导入本机 aria2c 二进制；不影响 m3u8 / MPD 下载'}
              </div>
              {!aria2.ready && (
                <div className="row wrap" style={{ marginTop: 8, gap: 8 }}>
                  {(engineInfo?.brew.available ?? true) && (
                    <button
                      className="btn primary small"
                      disabled={!!busy}
                      onClick={() => void installAria2Brew()}
                    >
                      {busy === 'aria2' && aria2Action === 'brew' ? '安装中…' : '用 Homebrew 安装'}
                    </button>
                  )}
                  <button
                    className="btn small"
                    disabled={!!busy}
                    onClick={() => aria2InputRef.current?.click()}
                  >
                    {busy === 'aria2' && aria2Action === 'import' ? '导入中…' : '导入 aria2c 二进制'}
                  </button>
                  <input
                    ref={aria2InputRef}
                    type="file"
                    style={{ display: 'none' }}
                    onChange={(e) => {
                      const file = e.target.files?.[0]
                      e.target.value = ''
                      if (file) void importAria2(file)
                    }}
                  />
                </div>
              )}
            </div>
          </div>

          <div className="onboard-row">
            <span className={`onboard-mark ${ffmpeg.native ? 'ok' : 'warn'}`}>
              {ffmpeg.native ? '✓' : '!'}
            </span>
            <div className="onboard-info">
              <strong>ffmpeg（音视频合并）</strong>
              <div className="faint small">
                {!ffmpeg.path
                  ? '未找到，点右侧按钮安装原生 arm64 静态版'
                  : ffmpeg.needsRosetta
                    ? `当前是 ${ffmpeg.arch}（走 Rosetta，较慢），建议装原生版`
                    : `已就绪 · ${ffmpeg.arch || '架构未知'}`}
              </div>
            </div>
            <button
              className={`btn small${ffmpeg.native ? '' : ' primary'}`}
              disabled={!!busy}
              onClick={() => void installFfmpeg()}
            >
              {!ffmpeg.path ? '一键安装' : ffmpeg.needsRosetta ? '换原生版' : '重新安装'}
            </button>
          </div>

          <div className="form-field" style={{ marginTop: 16 }}>
            <label>ffmpeg 下载源</label>
            <select
              value={settings.ffmpeg.source}
              disabled={!!busy}
              onChange={(e) => void changeSource(e.target.value)}
            >
              {sources.map((src) => (
                <option value={src.id} key={src.id}>
                  {src.label}
                </option>
              ))}
            </select>
            <div className="hint">选完即存；直连时优先国内镜像，失败会自动换源</div>
          </div>
          {settings.ffmpeg.source === 'custom' && (
            <input
              className="wide-input"
              placeholder="https://你的镜像/pypi 或完整 .whl 地址"
              value={customUrl}
              onChange={(e) => setCustomUrl(e.target.value)}
              onBlur={() => void saveCustomUrl()}
            />
          )}

          {progress && (
            <div className="transfer" style={{ marginTop: 12 }}>
              <div className="bar">
                <i style={{ width: `${progress.percent}%` }} />
              </div>
              <span className="faint small">
                {stageLabel(progress.stage)} {progress.percent > 0 ? `${progress.percent.toFixed(0)}%` : ''}
                {progress.message ? ` · ${progress.message}` : ''}
              </span>
            </div>
          )}
          {ffmpeg.needsRosetta && (
            <p className="hint warn">内核自带的 x86_64 ffmpeg 不在候选列表里，这里显示的是系统里的 Rosetta 版。</p>
          )}
          {health?.kernel?.version && (
            <p className="faint small">内核版本：{health.kernel.version}</p>
          )}
        </div>
      )}

      {step === 2 && (
        <div className="onboard-page">
          <h2>设置默认保存目录</h2>
          <p className="muted small">下载完成时产物会放到这里；之后也可以在设置里改。</p>
          <div className="onboard-row">
            <span className={`onboard-mark ${saveDir.ready ? 'ok' : 'warn'}`}>
              {saveDir.ready ? '✓' : '!'}
            </span>
            <div className="onboard-info">
              <strong>{saveDir.path}</strong>
              <div className="faint small">
                {saveDir.ready
                  ? '目录存在且可写'
                  : saveDir.exists
                    ? '目录存在但不可写，请换一个'
                    : '目录不存在'}
              </div>
            </div>
          </div>
          <div className="row" style={{ gap: 8, marginTop: 12 }}>
            <button className="btn primary" onClick={() => setDirOpen(true)}>
              选择目录
            </button>
            <button className="btn" onClick={() => void useDefaultDir()}>
              自动创建 ~/Movies
            </button>
          </div>
        </div>
      )}

      {step === 3 && (
        <div className="onboard-page">
          <h2>准备就绪</h2>
          <ul className="onboard-list">
            <li>流媒体内核：{kernel.ready ? kernel.version || '已就绪' : '未安装（可继续下载后再装）'}</li>
            <li>ffmpeg：{ffmpeg.path ? ffmpeg.arch || '已就绪' : '未安装（合并会失败）'}</li>
            <li>aria2（HTTP/BT）：{aria2.ready ? aria2.version || '已就绪' : '未找到（不影响流媒体下载）'}</li>
            <li>保存目录：{saveDir.path}</li>
          </ul>
          <p className="muted small">点「开始使用」后引导不会再自动出现；可在设置顶部重新运行。</p>
        </div>
      )}

      {dirOpen && (
        <DirPicker
          initial={saveDir.path}
          onClose={() => setDirOpen(false)}
          onPick={(p) => void pickDir(p)}
        />
      )}
    </Modal>
  )
}
