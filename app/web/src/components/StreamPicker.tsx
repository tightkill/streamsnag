import { useEffect, useState } from 'react'
import { api, humanBytes } from '../api'
import type { MediaType, SegmentDto, StreamDto } from '../types'

export interface Selection {
  video: string[]
  audio: string[]
  subtitle: string[]
}

interface Props {
  probeId: string
  streams: StreamDto[]
  selection: Selection
  onChange: (next: Selection) => void
}

const GROUPS: { type: MediaType; label: string; hint: string; icon: JSX.Element }[] = [
  {
    type: 'video',
    label: '视频',
    hint: '单选',
    icon: (
      <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4">
        <rect x="1.8" y="3.2" width="12.4" height="9.6" rx="2" />
        <path d="M6.8 6.3l3.4 1.7-3.4 1.7V6.3Z" fill="currentColor" stroke="none" />
      </svg>
    ),
  },
  {
    type: 'audio',
    label: '音频',
    hint: '可多选',
    icon: (
      <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4">
        <path d="M6 12V4l6-1.2v8" strokeLinejoin="round" />
        <circle cx="4.6" cy="12" r="1.5" />
        <circle cx="10.6" cy="10.8" r="1.5" />
      </svg>
    ),
  },
  {
    type: 'subtitle',
    label: '字幕',
    hint: '可多选',
    icon: (
      <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4">
        <rect x="1.8" y="3" width="12.4" height="10" rx="2" />
        <path d="M4.2 9.6h5.2M4.2 6.6h7.6" strokeLinecap="round" />
      </svg>
    ),
  },
]

export function fmtDuration(sec?: number | null): string {
  if (sec == null || !Number.isFinite(sec) || sec < 0) return '—'
  const total = Math.round(sec)
  const h = Math.floor(total / 3600)
  const m = Math.floor((total % 3600) / 60)
  const s = total % 60
  const mm = h > 0 ? String(m).padStart(2, '0') : String(m)
  return h > 0 ? `${h}:${mm}:${String(s).padStart(2, '0')}` : `${mm}:${String(s).padStart(2, '0')}`
}

function bandwidthText(bw?: number | null): string | null {
  if (!bw) return null
  if (bw >= 1_000_000) return `${(bw / 1_000_000).toFixed(2)} Mbps`
  return `${Math.round(bw / 1000)} Kbps`
}

function specs(s: StreamDto): string[] {
  const list: string[] = []
  const bw = bandwidthText(s.bandwidth)
  if (bw) list.push(bw)
  if (s.codecs) list.push(s.codecs)
  if (s.frameRate && s.mediaType === 'video') list.push(`${s.frameRate} fps`)
  if (s.channels && s.mediaType === 'audio') list.push(`${s.channels} 声道`)
  return list
}

function primaryName(s: StreamDto): string {
  if (s.mediaType === 'video') return s.resolution || '未知分辨率'
  return s.name || s.language || (s.groupId ? `轨道 ${s.groupId}` : '未命名轨道')
}

function secondaryName(s: StreamDto): string[] {
  const list: string[] = []
  if (s.mediaType === 'video') {
    if (s.role) list.push(s.role)
  } else {
    if (s.name && s.language) list.push(s.language)
    if (s.groupId) list.push(`#${s.groupId}`)
  }
  return list
}

function SegmentList({ probeId, stream }: { probeId: string; stream: StreamDto }) {
  const [segments, setSegments] = useState<SegmentDto[] | null>(null)
  const [error, setError] = useState('')

  useEffect(() => {
    let alive = true
    setSegments(null)
    setError('')
    api
      .probeSegments(probeId, stream.id)
      .then((r) => {
        if (alive) setSegments(r.segments)
      })
      .catch((e) => {
        if (alive) setError((e as Error).message)
      })
    return () => {
      alive = false
    }
  }, [probeId, stream.id])

  if (error) {
    return (
      <div className="segment-panel">
        <p className="notice err small">{error}</p>
      </div>
    )
  }
  if (!segments) {
    return (
      <div className="segment-panel">
        <div className="segment-grid" aria-hidden="true">
          {[0, 1, 2].map((i) => (
            <div className="skeleton-row" key={i}>
              <span className="skeleton w-40" />
              <span className="skeleton w-56" />
              <span className="skeleton w-full" />
              <span className="skeleton w-72" />
            </div>
          ))}
        </div>
        <p className="faint small" style={{ marginTop: 8 }}>
          正在读取分片…
        </p>
      </div>
    )
  }
  if (segments.length === 0) {
    return (
      <div className="segment-panel">
        <div className="segment-empty">
          <svg width="20" height="20" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
            <rect x="2.5" y="3.5" width="15" height="13" rx="3" />
            <path d="M2.5 8h15M8 8v8.5" />
          </svg>
          <span>这条轨道没有可展示的分片明细（可能是 DASH 或直播源）</span>
        </div>
      </div>
    )
  }

  const totalDuration = segments.reduce((acc, s) => acc + (s.duration || 0), 0)
  const knownBytes = segments.reduce((acc, s) => acc + (s.bytes || 0), 0)
  const encrypted = segments.some((s) => s.encrypted)

  return (
    <div className="segment-panel">
      <div className="segment-summary">
        <strong>{segments.length} 个分片</strong>
        <span>总时长 {fmtDuration(totalDuration)}</span>
        {knownBytes > 0 && <span>约 {humanBytes(knownBytes)}</span>}
        {encrypted ? <span className="badge warn">加密分片</span> : <span>未加密</span>}
      </div>
      <div className="segment-scroll">
        <table>
          <thead>
            <tr>
              <th style={{ width: 56 }}>序号</th>
              <th style={{ width: 78 }}>时长</th>
              <th style={{ width: 92 }}>大小</th>
              <th style={{ width: 88 }}>加密</th>
              <th>分片地址</th>
            </tr>
          </thead>
          <tbody>
            {segments.map((seg) => (
              <tr key={`${seg.index}-${seg.url}`}>
                <td className="mono">{seg.index + 1}</td>
                <td>{seg.duration != null ? `${seg.duration.toFixed(1)}s` : '—'}</td>
                <td>{seg.bytes ? humanBytes(seg.bytes) : '—'}</td>
                <td>
                  {seg.encrypted ? (
                    <span className="badge warn">{seg.encryption || '加密'}</span>
                  ) : (
                    <span className="faint">无</span>
                  )}
                </td>
                <td className="segment-url" title={seg.url}>
                  {seg.url}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  )
}

export function StreamPicker({ probeId, streams, selection, onChange }: Props) {
  const [expandedId, setExpandedId] = useState<string | null>(null)

  const toggle = (type: MediaType, id: string, checked: boolean) => {
    if (type === 'video') {
      onChange({ ...selection, video: checked ? [id] : [] })
      return
    }
    const current = selection[type]
    const next = checked ? [...current, id] : current.filter((x) => x !== id)
    onChange({ ...selection, [type]: next } as Selection)
  }

  const bestVideo = streams
    .filter((s) => s.mediaType === 'video')
    .reduce<StreamDto | null>(
      (acc, v) => (!acc || (v.bandwidth || 0) > (acc.bandwidth || 0) ? v : acc),
      null,
    )

  const totalSegments = streams.reduce((acc, s) => acc + (s.segmentsCount || 0), 0)

  return (
    <div className="streams">
      {streams.length > 0 && (
        <div className="streams-overview">
          <span className="overview-stat">
            <b>{streams.length}</b>
            <span>条轨道</span>
          </span>
          {totalSegments > 0 && (
            <>
              <span className="overview-sep" />
              <span className="overview-stat">
                <b>{streams.filter((s) => (s.segmentsCount || 0) > 0).length}</b>
                <span>条带分片信息</span>
              </span>
              <span className="overview-sep" />
              <span className="overview-stat">
                <b>{totalSegments}</b>
                <span>个分片</span>
              </span>
            </>
          )}
        </div>
      )}
      {GROUPS.map(({ type, label: groupLabel, hint, icon }) => {
        const list = streams.filter((s) => s.mediaType === type)
        if (list.length === 0) return null
        const chosen = selection[type]
        return (
          <section key={type} className="stream-group">
            <div className="group-head">
              <span className={`group-icon ${type}`}>{icon}</span>
              <strong>{groupLabel}</strong>
              <span className="muted small">
                {list.length} 条 · {hint} · 已选 {chosen.length}
              </span>
            </div>
            <div className="stream-list">
              {list.map((s) => {
                const picked = chosen.includes(s.id)
                const secondary = secondaryName(s)
                const specList = specs(s)
                const live = s.isLive ?? false
                const locked = s.encrypted ?? false
                const hasSegments = s.segmentsCount != null && s.segmentsCount > 0
                return (
                  <div
                    key={s.id}
                    className={`stream-row ${type}${picked ? ' picked' : ''}`}
                  >
                    <div className="stream-row-main">
                      <label className="stream-pick">
                        <input
                          type={type === 'video' ? 'radio' : 'checkbox'}
                          name={`media-${type}`}
                          checked={picked}
                          onChange={(e) => toggle(type, s.id, e.target.checked)}
                        />
                        <div className="stream-info">
                          <div className="stream-title-line">
                            <span className="stream-title">{primaryName(s)}</span>
                            {secondary.map((x) => (
                              <span key={x} className="stream-sub">
                                {x}
                              </span>
                            ))}
                            {type === 'video' && bestVideo && s.id === bestVideo.id && (
                              <span className="badge accent">最高码率</span>
                            )}
                            {live && <span className="badge warn">直播</span>}
                            {locked && <span className="badge warn">加密</span>}
                          </div>
                          {specList.length > 0 && (
                            <div className="stream-specs">{specList.join(' · ')}</div>
                          )}
                        </div>
                      </label>
                      <div className="stream-side">
                        <div className="stream-metrics">
                          <span className="stream-metric">
                            <b>{hasSegments ? s.segmentsCount : '—'}</b>
                            <i>分片</i>
                          </span>
                          <span className="stream-metric">
                            <b>{fmtDuration(s.totalDuration)}</b>
                            <i>时长</i>
                          </span>
                        </div>
                        <button
                          className={`btn ghost small${expandedId === s.id ? ' active' : ''}`}
                          onClick={() => setExpandedId((cur) => (cur === s.id ? null : s.id))}
                        >
                          {expandedId === s.id ? '收起分片' : '查看分片'}
                        </button>
                      </div>
                    </div>
                    {expandedId === s.id && <SegmentList probeId={probeId} stream={s} />}
                  </div>
                )
              })}
            </div>
          </section>
        )
      })}
    </div>
  )
}

/** 默认选中：最高码率视频 + 第一条音频 + 全部字幕。 */
export function defaultSelection(streams: StreamDto[]): Selection {
  const videos = streams.filter((s) => s.mediaType === 'video')
  const audios = streams.filter((s) => s.mediaType === 'audio')
  const subs = streams.filter((s) => s.mediaType === 'subtitle')
  const best = videos.reduce<StreamDto | null>(
    (acc, v) => (!acc || (v.bandwidth || 0) > (acc.bandwidth || 0) ? v : acc),
    null,
  )
  return {
    video: best ? [best.id] : [],
    audio: audios.length ? [audios[0].id] : [],
    subtitle: subs.map((s) => s.id),
  }
}
