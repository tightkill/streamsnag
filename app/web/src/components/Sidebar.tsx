interface Props {
  view: 'tasks' | 'settings'
  onNavigate: (v: 'tasks' | 'settings') => void
  onNewTask: () => void
  taskCount: number
  activeCount: number
  /** daemon 探活结果（/api/health 轮询） */
  daemonOnline: boolean
  kernelVersion?: string | null
  version: string
}

const icons = {
  tasks: (
    <svg width="17" height="17" viewBox="0 0 18 18" fill="none" stroke="currentColor" strokeWidth="1.5">
      <rect x="2.2" y="3" width="13.6" height="12" rx="3" />
      <path d="M6 7.2h6M6 10.6h4" strokeLinecap="round" />
    </svg>
  ),
  new: (
    <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.8">
      <path d="M8 3v10M3 8h10" strokeLinecap="round" />
    </svg>
  ),
  settings: (
    <svg width="17" height="17" viewBox="0 0 18 18" fill="none" stroke="currentColor" strokeWidth="1.4">
      <circle cx="9" cy="9" r="2.4" />
      <path
        d="M9 1.8v1.8M9 14.4v1.8M1.8 9h1.8M14.4 9h1.8M3.9 3.9l1.3 1.3M12.8 12.8l1.3 1.3M14.1 3.9l-1.3 1.3M5.2 12.8l-1.3 1.3"
        strokeLinecap="round"
      />
    </svg>
  ),
}

export function Sidebar({
  view,
  onNavigate,
  onNewTask,
  taskCount,
  activeCount,
  daemonOnline,
  kernelVersion,
  version,
}: Props) {
  return (
    <aside className="sidebar">
      <div className="brand">
        <div className="mark" aria-hidden="true">
          <svg width="18" height="18" viewBox="0 0 20 20" fill="none">
            <path d="M10 3.2v8.2m0 0L6.6 8M10 11.4L13.4 8" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" />
            <path d="M4.2 13.2c1.6 1.5 3.6 2.3 5.8 2.3s4.2-.8 5.8-2.3" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" />
          </svg>
        </div>
        <div>
          <div className="name">拾流</div>
          <div className="sub">StreamSnag</div>
        </div>
      </div>

      <button className="nav-new" onClick={onNewTask}>
        {icons.new}
        <span>新建任务</span>
      </button>

      <div className="nav-label">工作台</div>
      <button
        className={`nav-item${view === 'tasks' ? ' active' : ''}`}
        onClick={() => onNavigate('tasks')}
      >
        {icons.tasks}
        <span>任务</span>
        {taskCount > 0 && (
          <span className="count">{activeCount > 0 ? `${activeCount} 进行中` : taskCount}</span>
        )}
      </button>

      <button
        className={`nav-item${view === 'settings' ? ' active' : ''}`}
        onClick={() => onNavigate('settings')}
      >
        {icons.settings}
        <span>设置</span>
      </button>

      <div className="sidebar-foot">
        <div className="svc-line">
          <span className={`svc-dot${daemonOnline ? ' on' : ' off'}`} />
          {daemonOnline ? '服务在线' : '服务离线'}
        </div>
        <div className="foot-meta">
          <span>内核 {kernelVersion ? kernelVersion.split('+')[0] : '未就绪'}</span>
          <span>v{version}</span>
        </div>
      </div>
    </aside>
  )
}
