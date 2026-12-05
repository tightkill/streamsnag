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
    <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4">
      <path d="M2.5 4h11M2.5 8h11M2.5 12h7" strokeLinecap="round" />
    </svg>
  ),
  new: (
    <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4">
      <path d="M8 3v10M3 8h10" strokeLinecap="round" />
    </svg>
  ),
  settings: (
    <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3">
      <circle cx="8" cy="8" r="2.2" />
      <path d="M8 1.6v1.6M8 12.8v1.6M1.6 8h1.6M12.8 8h1.6M3.6 3.6l1.1 1.1M11.3 11.3l1.1 1.1M12.4 3.6l-1.1 1.1M4.7 11.3l-1.1 1.1" strokeLinecap="round" />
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
        <div className="mark">N</div>
        <div>
          <div className="name">拾流</div>
          <div className="sub">StreamSnag · 本地下载器</div>
        </div>
      </div>

      <button className="nav-new" onClick={onNewTask}>
        {icons.new}
        <span>新建任务</span>
      </button>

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
        内核 {kernelVersion ? kernelVersion.split('+')[0] : '未就绪'}
        <br />
        v{version}
      </div>
    </aside>
  )
}
