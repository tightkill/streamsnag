import type { MediaType, StreamDto } from '../types'

export interface Selection {
  video: string[]
  audio: string[]
  subtitle: string[]
}

interface Props {
  streams: StreamDto[]
  selection: Selection
  onChange: (next: Selection) => void
}

const GROUPS: { type: MediaType; label: string; hint: string }[] = [
  { type: 'video', label: '视频', hint: '单选' },
  { type: 'audio', label: '音频', hint: '可多选' },
  { type: 'subtitle', label: '字幕', hint: '可多选' },
]

function spec(s: StreamDto): string {
  return [
    s.resolution,
    s.bandwidth ? `${Math.round(s.bandwidth / 1000)} Kbps` : null,
    s.codecs,
    s.frameRate ? `${s.frameRate}fps` : null,
    s.channels ? `${s.channels}CH` : null,
    s.role,
  ]
    .filter(Boolean)
    .join(' · ')
}

function label(s: StreamDto): string {
  // 视频没有语言信息，展示 id 只会变成 bw8052613 这种噪音
  if (s.mediaType === 'video') return s.role || '—'
  const bits = [s.language, s.name, s.groupId ? `#${s.groupId}` : null].filter(Boolean)
  return bits.length ? bits.join(' ') : '—'
}

export function StreamPicker({ streams, selection, onChange }: Props) {
  const toggle = (type: MediaType, id: string, checked: boolean) => {
    if (type === 'video') {
      onChange({ ...selection, video: checked ? [id] : [] })
      return
    }
    const current = selection[type]
    const next = checked ? [...current, id] : current.filter((x) => x !== id)
    onChange({ ...selection, [type]: next } as Selection)
  }

  return (
    <div className="streams">
      {GROUPS.map(({ type, label: groupLabel, hint }) => {
        const list = streams.filter((s) => s.mediaType === type)
        if (list.length === 0) return null
        const chosen = selection[type]
        // 整列都是「—」的就没必要占位置（视频没有语言信息，解析阶段也拿不到分片数）
        const showLang = list.some((s) => s.language || s.name)
        const showSegs = list.some((s) => !!s.segmentsCount)
        return (
          <section key={type} className="stream-group">
            <div className="group-head">
              <strong>{groupLabel}</strong>
              <span className="muted">
                {list.length} 条 · {hint} · 已选 {chosen.length}
              </span>
            </div>
            <table>
              <thead>
                <tr>
                  <th style={{ width: 36 }} />
                  <th>规格</th>
                  {showLang && <th style={{ width: 180 }}>语言 / 名称</th>}
                  {showSegs && <th style={{ width: 70 }}>分片</th>}
                </tr>
              </thead>
              <tbody>
                {list.map((s) => (
                  <tr key={s.id} className={chosen.includes(s.id) ? 'picked' : ''}>
                    <td>
                      <input
                        type={type === 'video' ? 'radio' : 'checkbox'}
                        name={`media-${type}`}
                        checked={chosen.includes(s.id)}
                        onChange={(e) => toggle(type, s.id, e.target.checked)}
                      />
                    </td>
                    <td>{spec(s)}</td>
                    {showLang && <td className="muted">{label(s)}</td>}
                    {showSegs && (
                      <td className="muted">{s.segmentsCount ? s.segmentsCount : '—'}</td>
                    )}
                  </tr>
                ))}
              </tbody>
            </table>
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
