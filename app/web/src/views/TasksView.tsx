import type { JobView } from '../types'
import { TaskCard } from '../components/TaskCard'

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
}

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
}: Props) {
  const active = jobs.filter((j) =>
    ['queued', 'preparing', 'downloading', 'merging', 'muxing', 'canceling'].includes(j.state),
  ).length

  return (
    <div>
      <div className="page-head">
        <div>
          <h1>任务</h1>
          <p>
            {jobs.length === 0
              ? '还没有任务'
              : `${jobs.length} 个任务${active > 0 ? ` · ${active} 个进行中` : ''}`}
          </p>
        </div>
        <div className="row">
          <button className="btn ghost" onClick={onRefresh} disabled={loading}>
            刷新
          </button>
        </div>
      </div>

      {jobs.length === 0 ? (
        <div className="empty">
          <svg
            className="empty-art"
            width="88"
            height="72"
            viewBox="0 0 88 72"
            fill="none"
            aria-hidden="true"
          >
            <rect x="14" y="14" width="60" height="44" rx="8" stroke="currentColor" strokeWidth="2" />
            <path
              d="M32 6h24a4 4 0 0 1 4 4v4H28v-4a4 4 0 0 1 4-4Z"
              stroke="currentColor"
              strokeWidth="2"
            />
            <path
              d="M44 26v16m0 0-6-6m6 6 6-6"
              stroke="currentColor"
              strokeWidth="2.4"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
            <path d="M28 50h32" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round" opacity="0.45" />
          </svg>
          <strong>暂无下载任务</strong>
          粘贴一个 m3u8 / mpd 链接，或把播放列表文件拖进窗口
          <div style={{ marginTop: 16 }}>
            <button className="btn primary" onClick={onNew}>
              新建任务
            </button>
          </div>
        </div>
      ) : (
        <div className="task-list">
          {jobs.map((j) => (
            <TaskCard
              key={j.id}
              job={j}
              onCancel={onCancel}
              onResume={onResume}
              onDelete={onDelete}
              onReveal={onReveal}
              onClearLogs={onClearLogs}
            />
          ))}
        </div>
      )}
    </div>
  )
}
