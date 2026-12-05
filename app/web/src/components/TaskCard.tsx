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
  canceling: '正在停止',
  canceled: '已取消',
  interrupted: '已中断',
}

const ACTIVE = ['queued', 'preparing', 'downloading', 'merging', 'muxing', 'canceling']

function tone(state: string): string {
  if (state === 'done') return 'ok'
  if (state === 'failed') return 'err'
  if (['interrupted', 'canceled', 'canceling'].includes(state)) return 'warn'
  return 'active'
}

function dotTone(state: string, active: boolean): string {
  if (state === 'done') return 'ok'
  if (state === 'failed') return 'err'
  if (['interrupted', 'canceled', 'canceling'].includes(state)) return 'warn'
  return active ? 'active' : ''
}

interface Props {
  job: JobView
  onCancel: (id: string) => void
  onResume: (id: string, muxFormat?: string) => void
  onDelete: (id: string) => void
  onReveal: (id: string) => void
  onClearLogs: (id: string) => void
}

export function TaskCard({ job, onCancel, onResume, onDelete, onReveal, onClearLogs }: Props) {
  const [showLogs, setShowLogs] = useState(false)
  const active = ACTIVE.includes(job.state)
  const busy = ['merging', 'muxing'].includes(job.state)
  const percent = job.state === 'done' ? 100 : Math.min(100, Math.max(0, job.percent))
  const fileName = job.outputs.length ? job.outputs[0].split('/').pop() : null

  return (
    <article className={`task${job.state === 'done' ? ' done' : ''}`}>
      <div className="task-head">
        <span className={`dot ${dotTone(job.state, active)}`} />
        <div className="task-title">
          <div className="name" title={fileName || job.saveName}>
            {fileName || job.saveName}
          </div>
          <div className="meta">
            <span className={`chip ${tone(job.state)}`}>{LABEL[job.state] || job.state}</span>
            {job.state === 'queued' && <span>排队第 {job.queuePosition ?? '-'} 位</span>}
            <span>{job.threads} 线程</span>
            {job.proxy && <span>代理 {job.proxy}</span>}
          </div>
        </div>
        <div className="task-actions">
          {job.canResume && (
            <button className="btn primary" onClick={() => onResume(job.id)}>
              继续
            </button>
          )}
          {job.state === 'failed' && job.canResume && (
            <button className="btn" onClick={() => onResume(job.id, 'mkv')} title="换 MKV 混流">
              换 MKV
            </button>
          )}
          {active && (
            <button className="btn" onClick={() => onCancel(job.id)}>
              停止
            </button>
          )}
          <button className="btn ghost" onClick={() => onReveal(job.id)} title={job.saveDir}>
            打开目录
          </button>
          {!active && (
            <button className="btn ghost danger" onClick={() => onDelete(job.id)}>
              移除
            </button>
          )}
          <button className="btn ghost" onClick={() => setShowLogs((v) => !v)}>
            {showLogs ? '收起' : '日志'}
          </button>
        </div>
      </div>

      <div className={`bar${job.state === 'done' ? ' done' : ''}${busy ? ' indeterminate' : ''}`}>
        <i style={{ width: `${percent}%` }} />
      </div>

      <div className="task-foot">
        <span className="task-percent">{percent.toFixed(1)}%</span>
        <span>
          {humanBytes(job.bytes)} / {job.totalBytes ? humanBytes(job.totalBytes) : '计算中'}
        </span>
        {job.state === 'downloading' && (
          <>
            <span>{humanBytes(job.speed)}/s</span>
            <span>剩余 {humanEta(job.eta)}</span>
          </>
        )}
        {job.state === 'done' && fileName && <span>已保存到 {job.saveDir}</span>}
      </div>

      {job.error && <div className="task-error">{job.error}</div>}

      {showLogs && (
        <>
          {job.logs.length > 0 && (
            <div className="logs-head">
              <span className="faint small">{job.logs.length} 条</span>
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
        </>
      )}
    </article>
  )
}
