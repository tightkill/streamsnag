import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import type { JobView } from '../types'
import { TaskCard } from '../components/TaskCard'
import { Modal } from '../components/Modal'

interface Props {
  jobs: JobView[]
  loading: boolean
  onNew: () => void
  onRefresh: () => void
  onCancel: (id: string) => void
  onResume: (id: string, muxFormat?: string) => void
  onDelete: (id: string) => void
  onReveal: (id: string) => void
  onClearLogs: (id: string) => void
  onPlayJob: (id: string) => void
  onBatchPause: (ids: string[]) => Promise<void>
  onBatchResume: (ids: string[]) => Promise<void>
  onBatchDelete: (ids: string[]) => Promise<void>
}

type Filter = 'all' | 'active' | 'paused' | 'failed' | 'done'

const ACTIVE = ['queued', 'preparing', 'downloading', 'merging', 'muxing', 'canceling']
const PAUSABLE = ['queued', 'preparing', 'downloading', 'merging', 'muxing']

function inFilter(job: JobView, filter: Filter): boolean {
  switch (filter) {
    case 'active':
      return ACTIVE.includes(job.state)
    case 'paused':
      return job.state === 'canceled' || job.state === 'interrupted'
    case 'failed':
      return job.state === 'failed'
    case 'done':
      return job.state === 'done'
    default:
      return true
  }
}

const FILTERS: { key: Filter; label: string }[] = [
  { key: 'all', label: '全部' },
  { key: 'active', label: '进行中' },
  { key: 'paused', label: '已暂停' },
  { key: 'failed', label: '失败' },
  { key: 'done', label: '已完成' },
]

export function TasksView({
  jobs,
  loading,
  onNew,
  onRefresh,
  onCancel,
  onResume,
  onDelete,
  onReveal,
  onClearLogs,
  onPlayJob,
  onBatchPause,
  onBatchResume,
  onBatchDelete,
}: Props) {
  const [filter, setFilter] = useState<Filter>('all')
  const [selected, setSelected] = useState<Set<string>>(() => new Set())
  const [confirmDelete, setConfirmDelete] = useState<string[] | null>(null)
  const [batching, setBatching] = useState(false)
  const selectAllRef = useRef<HTMLInputElement | null>(null)

  const visible = useMemo(() => jobs.filter((j) => inFilter(j, filter)), [jobs, filter])
  const counts = useMemo(() => {
    const map: Record<Filter, number> = { all: jobs.length, active: 0, paused: 0, failed: 0, done: 0 }
    for (const j of jobs) {
      if (j.state === 'canceled' || j.state === 'interrupted') map.paused++
      else if (j.state === 'failed') map.failed++
      else if (j.state === 'done') map.done++
      else map.active++
    }
    return map
  }, [jobs])

  // 任务被移除后同步清理选中态
  useEffect(() => {
    setSelected((prev) => {
      if (prev.size === 0) return prev
      const ids = new Set(jobs.map((j) => j.id))
      const next = new Set([...prev].filter((id) => ids.has(id)))
      return next.size === prev.size ? prev : next
    })
  }, [jobs])

  const selectedJobs = useMemo(() => jobs.filter((j) => selected.has(j.id)), [jobs, selected])
  const pauseIds = useMemo(
    () => selectedJobs.filter((j) => PAUSABLE.includes(j.state)).map((j) => j.id),
    [selectedJobs],
  )
  const resumeIds = useMemo(
    () => selectedJobs.filter((j) => j.canResume).map((j) => j.id),
    [selectedJobs],
  )
  const deleteIds = useMemo(
    () => selectedJobs.filter((j) => !ACTIVE.includes(j.state)).map((j) => j.id),
    [selectedJobs],
  )

  const allVisibleSelected = visible.length > 0 && visible.every((j) => selected.has(j.id))
  const someVisibleSelected = visible.some((j) => selected.has(j.id))
  useEffect(() => {
    if (selectAllRef.current) {
      selectAllRef.current.indeterminate = someVisibleSelected && !allVisibleSelected
    }
  }, [someVisibleSelected, allVisibleSelected])

  const toggleSelect = useCallback((id: string) => {
    setSelected((prev) => {
      const next = new Set(prev)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }, [])

  const toggleSelectAll = () => {
    setSelected((prev) => {
      const next = new Set(prev)
      if (allVisibleSelected) {
        visible.forEach((j) => next.delete(j.id))
      } else {
        visible.forEach((j) => next.add(j.id))
      }
      return next
    })
  }

  const switchFilter = (next: Filter) => {
    setFilter(next)
    setSelected(new Set())
  }

  const runBatch = async (fn: (ids: string[]) => Promise<void>, ids: string[]) => {
    if (ids.length === 0 || batching) return
    setBatching(true)
    try {
      await fn(ids)
      setSelected(new Set())
    } finally {
      setBatching(false)
    }
  }

  const activeCount = counts.active

  return (
    <div>
      <div className="page-head">
        <div>
          <h1>任务</h1>
          <p>
            {jobs.length === 0
              ? '还没有任务'
              : `${jobs.length} 个任务${activeCount > 0 ? ` · ${activeCount} 个进行中` : ''}`}
          </p>
        </div>
        <div className="row">
          <button className="btn primary" onClick={onNew}>
            <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.8">
              <path d="M8 3v10M3 8h10" strokeLinecap="round" />
            </svg>
            新建任务
          </button>
        </div>
      </div>

      {jobs.length > 0 && (
        <>
          <div className="task-toolbar">
            <div className="filter-tabs">
              {FILTERS.map((f) => (
                <button
                  key={f.key}
                  className={`filter-tab${filter === f.key ? ' active' : ''}`}
                  onClick={() => switchFilter(f.key)}
                >
                  {f.label}
                  {counts[f.key] > 0 && <span>{counts[f.key]}</span>}
                </button>
              ))}
            </div>
            <div className="toolbar-right">
              <label className="select-all">
                <input
                  ref={selectAllRef}
                  type="checkbox"
                  checked={allVisibleSelected}
                  onChange={toggleSelectAll}
                />
                全选
              </label>
              <button className="btn ghost small" onClick={onRefresh} disabled={loading}>
                刷新
              </button>
            </div>
          </div>

          {selected.size > 0 && (
            <div className="selection-bar">
              <div className="selection-info">
                <strong>已选 {selected.size} 项</strong>
                <button className="link small" onClick={() => setSelected(new Set())}>
                  取消选择
                </button>
              </div>
              <div className="row">
                <button
                  className="btn small"
                  disabled={pauseIds.length === 0 || batching}
                  onClick={() => void runBatch(onBatchPause, pauseIds)}
                >
                  暂停{pauseIds.length > 0 ? ` (${pauseIds.length})` : ''}
                </button>
                <button
                  className="btn small"
                  disabled={resumeIds.length === 0 || batching}
                  onClick={() => void runBatch(onBatchResume, resumeIds)}
                >
                  继续{resumeIds.length > 0 ? ` (${resumeIds.length})` : ''}
                </button>
                <button
                  className="btn small danger"
                  disabled={deleteIds.length === 0 || batching}
                  onClick={() => setConfirmDelete(deleteIds)}
                >
                  删除{deleteIds.length > 0 ? ` (${deleteIds.length})` : ''}
                </button>
              </div>
            </div>
          )}
        </>
      )}

      {jobs.length === 0 ? (
        <div className="empty">
          <svg
            className="empty-art"
            width="96"
            height="80"
            viewBox="0 0 96 80"
            fill="none"
            aria-hidden="true"
          >
            <rect x="16" y="18" width="64" height="46" rx="10" stroke="currentColor" strokeWidth="2" />
            <path d="M34 10h28a4 4 0 0 1 4 4v4H30v-4a4 4 0 0 1 4-4Z" stroke="currentColor" strokeWidth="2" />
            <path
              d="M48 31v16m0 0-6.5-6.5M48 47l6.5-6.5"
              stroke="currentColor"
              strokeWidth="2.4"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
            <path d="M32 55h32" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round" opacity="0.4" />
          </svg>
          <strong>暂无下载任务</strong>
          粘贴 m3u8 / MPD / HTTP / 磁力链接，或把播放列表、.torrent 文件拖进窗口
          <div style={{ marginTop: 18 }}>
            <button className="btn primary" onClick={onNew}>
              新建任务
            </button>
          </div>
        </div>
      ) : visible.length === 0 ? (
        <div className="empty compact">
          <strong>这个筛选下没有任务</strong>
          <button className="link small" onClick={() => switchFilter('all')}>
            查看全部任务
          </button>
        </div>
      ) : (
        <div className="task-list">
          {visible.map((j) => (
            <TaskCard
              key={j.id}
              job={j}
              selected={selected.has(j.id)}
              onToggleSelect={toggleSelect}
              onCancel={onCancel}
              onResume={onResume}
              onDelete={onDelete}
              onReveal={onReveal}
              onClearLogs={onClearLogs}
              onPlay={onPlayJob}
            />
          ))}
        </div>
      )}

      {confirmDelete && (
        <Modal
          title="移除任务"
          onClose={() => setConfirmDelete(null)}
          footer={
            <div className="row" style={{ justifyContent: 'flex-end', gap: 8 }}>
              <button className="btn ghost" onClick={() => setConfirmDelete(null)}>
                取消
              </button>
              <button
                className="btn danger-solid"
                onClick={() => {
                  const ids = confirmDelete
                  setConfirmDelete(null)
                  void runBatch(onBatchDelete, ids)
                }}
              >
                移除 {confirmDelete.length} 个任务
              </button>
            </div>
          }
        >
          <p>确定移除选中的 {confirmDelete.length} 个任务吗？</p>
          <p className="muted small" style={{ marginTop: 8 }}>
            只删除任务记录和临时文件，已经下载完成的视频文件会保留在保存目录中。
          </p>
        </Modal>
      )}
    </div>
  )
}
