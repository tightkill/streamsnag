import { useState } from 'react'
import { humanBytes, humanEta } from '../api'
import type { JobView } from '../types'

const LABEL: Record<string, string> = {
  queued: '排队中',
  preparing: '准备中',
  downloading: '下载中',
  merging: '合并中',
  muxing: '混流中',
  done: '已完成',
  failed: '失败',
  canceling: '正在暂停',
  canceled: '已暂停',
  interrupted: '已中断',
}

const ACTIVE = ['queued', 'preparing', 'downloading', 'merging', 'muxing', 'canceling']
const KIND_LABEL = { stream: '流媒体', http: 'HTTP', magnet: 'BT' } as const

function tone(state: string): string {
  if (state === 'done') return 'ok'
  if (state === 'failed') return 'err'
  if (state === 'canceled' || state === 'interrupted') return 'warn'
  if (state === 'canceling') return 'active'
  if (state === 'queued') return 'queued'
  return 'active'
}

function StateIcon({ state }: { state: string }) {
  if (state === 'done') {
    return (
      <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.8">
        <path d="M3.4 8.4l3 3 6.2-6.6" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    )
  }
  if (state === 'failed') {
    return (
      <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.8">
        <path d="M4.2 4.2l7.6 7.6m0-7.6l-7.6 7.6" strokeLinecap="round" />
      </svg>
    )
  }
  if (state === 'canceled' || state === 'interrupted') {
    return (
      <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.8">
        <path d="M5.6 4.2v7.6M10.4 4.2v7.6" strokeLinecap="round" />
      </svg>
    )
  }
  if (state === 'queued') {
    return (
      <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5">
        <circle cx="8" cy="8" r="5.4" />
        <path d="M8 5v3.2l2 1.2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    )
  }
  if (state === 'merging' || state === 'muxing') {
    return (
      <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5">
        <path d="M8 2.4l5 2.7-5 2.7-5-2.7 5-2.7Z" strokeLinejoin="round" />
        <path d="M3.4 8.2L8 10.8l4.6-2.6M3.4 10.8L8 13.4l4.6-2.6" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    )
  }
  return (
    <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.7">
      <path d="M8 2.8v7.4m0 0L5.2 7.4M8 10.2l2.8-2.8M3.2 12.6h9.6" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  )
}

interface Props {
  job: JobView
  selected: boolean
  onToggleSelect: (id: string) => void
  onCancel: (id: string) => void
  onResume: (id: string, muxFormat?: string) => void
  onDelete: (id: string) => void
  onReveal: (id: string) => void
  onClearLogs: (id: string) => void
  onPlay: (id: string) => void
}

export function TaskCard({
  job,
  selected,
  onToggleSelect,
  onCancel,
  onResume,
  onDelete,
  onReveal,
  onClearLogs,
  onPlay,
}: Props) {
  const [showLogs, setShowLogs] = useState(false)
  const active = ACTIVE.includes(job.state)
  const busy = ['merging', 'muxing'].includes(job.state)
  const percent = job.state === 'done' ? 100 : Math.min(100, Math.max(0, job.percent))
  const fileName = job.outputs.length ? job.outputs[0].split('/').pop() : null
  const toneClass = tone(job.state)
  const live = job.isLive === true
  const liveRecording = live && job.state === 'downloading'
  const stateLabel =
    live && job.state === 'preparing'
      ? '准备录制'
      : live && job.state === 'downloading'
        ? '录制中'
        : LABEL[job.state] || job.state
  const indeterminate =
    busy ||
    liveRecording ||
    ((job.state === 'downloading' || job.state === 'preparing') && job.totalBytes === 0)

  return (
    <article
      className={`task${job.state === 'done' ? ' done' : ''}${selected ? ' selected' : ''}`}
    >
      <label className="task-select" title={selected ? '取消选择' : '选择任务'}>
        <input
          type="checkbox"
          checked={selected}
          onChange={() => onToggleSelect(job.id)}
        />
      </label>

      <div className="task-body">
        <div className="task-head">
          <span className={`state-icon ${toneClass}`}>
            <StateIcon state={job.state} />
          </span>
          <div className="task-title">
            <div className="name" title={fileName || job.saveName}>
              {fileName || job.saveName}
            </div>
            <div className="meta">
              <span className={`chip ${toneClass}`}>{stateLabel}</span>
              <span className="badge">{KIND_LABEL[job.kind]}</span>
              {live && <span className="badge warn">直播</span>}
              {job.state === 'queued' && <span>排队第 {job.queuePosition ?? '-'} 位</span>}
              {(job.kind === 'stream' || job.kind === 'http') && <span>{job.threads} 线程</span>}
              {job.kind === 'magnet' && job.peers != null && <span>{job.peers} peers</span>}
              {job.proxy && (
                <span className="meta-proxy" title={job.proxy}>
                  代理 {job.proxy}
                </span>
              )}
            </div>
          </div>
          <div className="task-actions">
            {job.kind === 'stream' && job.state !== 'done' && (
              <button
                className="btn small"
                onClick={() => onPlay(job.id)}
                title="边下边播：本地已下载分片优先，未下载部分自动回源"
              >
                边下边播
              </button>
            )}
            {job.canResume && (
              <button className="btn primary small" onClick={() => onResume(job.id)}>
                继续
              </button>
            )}
            {job.kind === 'stream' && job.state === 'failed' && job.canResume && (
              <button className="btn small" onClick={() => onResume(job.id, 'mkv')} title="换 MKV 混流">
                换 MKV
              </button>
            )}
            {active && job.state !== 'canceling' && (
              <button className="btn small" onClick={() => onCancel(job.id)}>
                暂停
              </button>
            )}
            <button className="btn ghost small" onClick={() => onReveal(job.id)} title={job.saveDir}>
              打开目录
            </button>
            <button
              className={`btn ghost small${showLogs ? ' active' : ''}`}
              onClick={() => setShowLogs((v) => !v)}
            >
              {showLogs ? '收起日志' : '日志'}
            </button>
            {!active && (
              <button className="btn ghost small danger" onClick={() => onDelete(job.id)}>
                移除
              </button>
            )}
          </div>
        </div>

        <div className={`bar${job.state === 'done' ? ' done' : ''}${indeterminate ? ' indeterminate' : ''}`}>
          <i style={{ width: `${percent}%` }} />
        </div>

        <div className="task-foot">
          {live && job.state !== 'done' ? (
            <>
              <span className="task-percent live">直播录制</span>
              <span>已录制 {humanBytes(job.bytes)}</span>
              {job.state === 'downloading' && (
                <>
                  <span className="foot-speed">{humanBytes(job.speed)}/s</span>
                  <span>持续录制中…</span>
                </>
              )}
              {job.state === 'canceled' && <span>可点「继续」重新开始录制</span>}
            </>
          ) : (
            <>
              {job.totalBytes > 0 ? (
                <>
                  <span className="task-percent">{percent.toFixed(1)}%</span>
                  <span>
                    {humanBytes(job.bytes)} / {humanBytes(job.totalBytes)}
                  </span>
                </>
              ) : (
                <>
                  <span className="task-percent">—</span>
                  <span>已下载 {humanBytes(job.bytes)}</span>
                </>
              )}
              {(job.state === 'downloading' || job.state === 'preparing') && (
                <>
                  <span className="foot-speed">↓ {humanBytes(job.speed)}/s</span>
                  {job.kind === 'magnet' && <span>↑ {humanBytes(job.uploadSpeed)}/s</span>}
                  {job.totalBytes > 0 && job.eta != null && job.speed > 0 && (
                    <span>剩余 {humanEta(job.eta)}</span>
                  )}
                </>
              )}
              {job.statusDetail && job.state !== 'done' && <span>{job.statusDetail}</span>}
              {job.state === 'done' && fileName && <span>已保存到 {job.saveDir}</span>}
            </>
          )}
        </div>

        {job.error && <div className="task-error">{job.error}</div>}

        {showLogs && (
          <div className="logs-wrap">
            {job.logs.length > 0 && (
              <div className="logs-head">
                <span className="faint small">{job.logs.length} 条日志</span>
                <button className="btn ghost small" onClick={() => onClearLogs(job.id)}>
                  清空日志
                </button>
              </div>
            )}
            <pre className="logs">
              {job.logs.length === 0
                ? '暂无日志'
                : job.logs.map((l) => `${l.level.padEnd(5)} ${l.text}`).join('\n')}
            </pre>
          </div>
        )}
      </div>
    </article>
  )
}
