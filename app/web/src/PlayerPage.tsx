import { PlayerSurface } from './components/StreamPlayerModal'
import type { PlayTrack } from './types'

/** 独立播放窗口页面：由 Tauri 壳以 `/?play=1&url=…&title=…&tracks=…&source=…` 打开 */
export function PlayerPage() {
  const params = new URLSearchParams(window.location.search)
  const url = params.get('url') || ''
  const title = params.get('title') || ''
  const source = params.get('source') === 'job' ? 'job' : 'online'
  let tracks: PlayTrack[] | undefined
  const rawTracks = params.get('tracks')
  if (rawTracks) {
    try {
      const parsed = JSON.parse(rawTracks) as unknown
      if (Array.isArray(parsed)) tracks = parsed as PlayTrack[]
    } catch {
      tracks = undefined
    }
  }
  const modeLabel = source === 'job' ? '边下边播' : '在线播放'

  return (
    <div className="player-window">
      <header className="player-window-head">
        <span className={`badge ${source === 'job' ? 'accent' : ''}`}>{modeLabel}</span>
        <strong className="player-window-title" title={title}>
          {title || '播放'}
        </strong>
      </header>
      <div className="player-window-stage">
        {url ? (
          <PlayerSurface url={url} tracks={tracks} source={source} variant="window" />
        ) : (
          <p className="notice player-error">缺少播放地址，请从主窗口重新打开</p>
        )}
      </div>
    </div>
  )
}
