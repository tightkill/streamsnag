import { useEffect, useRef, useState } from 'react'
import type { AdvancedOptions } from '../types'

interface Props {
  value: AdvancedOptions
  onChange: (patch: Partial<AdvancedOptions>) => void
}

function NumInput({
  value,
  min,
  max,
  onChange,
}: {
  value: number
  min: number
  max: number
  onChange: (v: number) => void
}) {
  const [text, setText] = useState(String(value))
  useEffect(() => setText(String(value)), [value])
  return (
    <input
      type="number"
      min={min}
      max={max}
      value={text}
      onChange={(e) => {
        const raw = e.target.value
        setText(raw)
        if (raw !== '') {
          const n = Number(raw)
          if (Number.isFinite(n)) onChange(Math.trunc(n))
        }
      }}
      onBlur={() => {
        let n = Number(text)
        if (!Number.isFinite(n)) n = min
        n = Math.min(max, Math.max(min, Math.trunc(n)))
        onChange(n)
        setText(String(n))
      }}
    />
  )
}

function Check({
  checked,
  onChange,
  label,
  hint,
}: {
  checked: boolean
  onChange: (v: boolean) => void
  label: string
  hint?: string
}) {
  return (
    <label className="adv-check">
      <input type="checkbox" checked={checked} onChange={(e) => onChange(e.target.checked)} />
      <span>
        {label}
        {hint && <small>{hint}</small>}
      </span>
    </label>
  )
}

type RangeMode = 'none' | 'index' | 'prefix' | 'time' | 'custom'

interface RangeState {
  mode: RangeMode
  start: string
  end: string
  count: string
  timeStart: string
  timeEnd: string
  raw: string
}

const EMPTY_RANGE: RangeState = {
  mode: 'none',
  start: '',
  end: '',
  count: '',
  timeStart: '',
  timeEnd: '',
  raw: '',
}

function parseRange(value: string): RangeState {
  const s = value.trim()
  if (!s) return { ...EMPTY_RANGE }
  let m = /^(\d+)-(\d*)$/.exec(s)
  if (m) return { ...EMPTY_RANGE, mode: 'index', start: m[1], end: m[2] }
  if (/^-\d+$/.test(s)) {
    return { ...EMPTY_RANGE, mode: 'prefix', count: String(Number(s.slice(1)) + 1) }
  }
  m = /^(\d{1,4}:\d{2}(?::\d{2})?)-(\d{1,4}:\d{2}(?::\d{2})?)$/.exec(s)
  if (m) return { ...EMPTY_RANGE, mode: 'time', timeStart: m[1], timeEnd: m[2] }
  return { ...EMPTY_RANGE, mode: 'custom', raw: s }
}

function composeRange(st: RangeState): string {
  switch (st.mode) {
    case 'none':
      return ''
    case 'index': {
      const start = st.start.trim()
      if (!start) return ''
      return `${start}-${st.end.trim()}`
    }
    case 'prefix': {
      const n = Number(st.count)
      if (!Number.isFinite(n) || n < 1) return ''
      return `-${Math.trunc(n) - 1}`
    }
    case 'time': {
      const a = st.timeStart.trim()
      const b = st.timeEnd.trim()
      return a && b ? `${a}-${b}` : ''
    }
    case 'custom':
      return st.raw.trim()
  }
}

/** 分片范围引导式输入：按序号 / 前 N 个分片 / 时间区间 / 自定义表达式，最终生成 --custom-range 值。 */
function RangeGuide({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  const [st, setSt] = useState<RangeState>(() => parseRange(value))
  const lastEmitted = useRef<string | null>(null)

  useEffect(() => {
    if (lastEmitted.current === value) return
    setSt(parseRange(value))
  }, [value])

  const emit = (next: RangeState) => {
    setSt(next)
    const composed = composeRange(next)
    lastEmitted.current = composed
    onChange(composed)
  }

  const patch = (p: Partial<RangeState>) => emit({ ...st, ...p })
  const preview = composeRange(st)

  return (
    <div className="range-guide">
      <select
        value={st.mode}
        onChange={(e) => {
          const mode = e.target.value as RangeMode
          if (mode === 'none') {
            emit({ ...st, mode, start: '', end: '', count: '', timeStart: '', timeEnd: '', raw: '' })
          } else {
            patch({ mode })
          }
        }}
      >
        <option value="none">不限制（完整下载）</option>
        <option value="index">按分片序号区间</option>
        <option value="prefix">下载前 N 个分片</option>
        <option value="time">按时间区间</option>
        <option value="custom">自定义表达式</option>
      </select>

      {st.mode === 'index' && (
        <div className="range-inputs">
          <input
            type="number"
            min={0}
            placeholder="起始分片，如 0"
            value={st.start}
            onChange={(e) => patch({ start: e.target.value })}
          />
          <span className="faint">至</span>
          <input
            type="number"
            min={0}
            placeholder="结束分片（留空到结尾）"
            value={st.end}
            onChange={(e) => patch({ end: e.target.value })}
          />
        </div>
      )}

      {st.mode === 'prefix' && (
        <div className="range-inputs">
          <span className="faint">前</span>
          <input
            type="number"
            min={1}
            placeholder="例如 100"
            value={st.count}
            onChange={(e) => patch({ count: e.target.value })}
          />
          <span className="faint">个分片</span>
        </div>
      )}

      {st.mode === 'time' && (
        <div className="range-inputs">
          <input
            placeholder="开始时间，如 05:00"
            value={st.timeStart}
            onChange={(e) => patch({ timeStart: e.target.value })}
          />
          <span className="faint">至</span>
          <input
            placeholder="结束时间，如 20:00"
            value={st.timeEnd}
            onChange={(e) => patch({ timeEnd: e.target.value })}
          />
        </div>
      )}

      {st.mode === 'custom' && (
        <div className="range-inputs">
          <input
            placeholder="直接填写表达式，如 0-10 / 10- / -99 / 05:00-20:00"
            value={st.raw}
            onChange={(e) => patch({ raw: e.target.value })}
          />
        </div>
      )}

      <div className="hint">
        {preview ? (
          <>
            将使用 <code>--custom-range {preview}</code>
          </>
        ) : (
          '仅对点播内容生效；按序号时下标从 0 开始'
        )}
      </div>
    </div>
  )
}

export function AdvancedFields({ value, onChange }: Props) {
  return (
    <div className="adv-groups">
      <section className="adv-group">
        <div className="adv-group-title">下载</div>
        <div className="adv-grid">
          <label className="adv-field">
            <span>分片重试次数</span>
            <NumInput
              value={value.downloadRetryCount}
              min={0}
              max={50}
              onChange={(v) => onChange({ downloadRetryCount: v })}
            />
            <div className="hint">--download-retry-count，单个分片失败后的重试次数（0–50）</div>
          </label>
          <label className="adv-field">
            <span>HTTP 请求超时（秒）</span>
            <NumInput
              value={value.httpRequestTimeout}
              min={1}
              max={3600}
              onChange={(v) => onChange({ httpRequestTimeout: v })}
            />
            <div className="hint">--http-request-timeout（1–3600）</div>
          </label>
          <label className="adv-field">
            <span>限速</span>
            <input
              placeholder="留空不限速，例如 15M / 100K"
              value={value.maxSpeed}
              onChange={(e) => onChange({ maxSpeed: e.target.value })}
            />
            <div className="hint">--max-speed，单位支持 M / K / Mbps / Kbps</div>
          </label>
          <label className="adv-field">
            <span>命名模板</span>
            <input
              placeholder="留空使用默认文件名；例如 <SaveName>_<Resolution>_<Bandwidth>"
              value={value.savePattern}
              onChange={(e) => onChange({ savePattern: e.target.value })}
            />
            <div className="hint">
              --save-pattern，需以 <code>&lt;SaveName&gt;</code> 开头（应用按该前缀识别产物），支持{' '}
              <code>&lt;Resolution&gt;</code>、<code>&lt;Codecs&gt;</code>、<code>&lt;Bandwidth&gt;</code>{' '}
              等变量
            </div>
          </label>
          <div className="adv-field full">
            <span>分片范围</span>
            <RangeGuide
              value={value.customRange}
              onChange={(v) => onChange({ customRange: v })}
            />
          </div>
        </div>
        <div className="adv-checks">
          <Check
            checked={value.checkSegmentsCount}
            onChange={(v) => onChange({ checkSegmentsCount: v })}
            label="校验分片数量"
            hint="--check-segments-count，实际下载数量与预期不一致时判失败"
          />
          <Check
            checked={value.concurrentDownload}
            onChange={(v) => onChange({ concurrentDownload: v })}
            label="并发下载音视频字幕"
            hint="--concurrent-download，同时下载不同轨道"
          />
          <Check
            checked={value.appendUrlParams}
            onChange={(v) => onChange({ appendUrlParams: v })}
            label="追加输入 URL 参数"
            hint="--append-url-params，把输入链接的 query 拼到分片地址"
          />
          <Check
            checked={value.noDateInfo}
            onChange={(v) => onChange({ noDateInfo: v })}
            label="混流不写入日期信息"
            hint="--no-date-info"
          />
        </div>
      </section>

      <section className="adv-group">
        <div className="adv-group-title">字幕</div>
        <div className="adv-grid">
          <label className="adv-field">
            <span>输出格式</span>
            <select
              value={value.subFormat || 'SRT'}
              onChange={(e) => onChange({ subFormat: e.target.value })}
            >
              <option value="SRT">SRT</option>
              <option value="VTT">VTT</option>
            </select>
            <div className="hint">--sub-format</div>
          </label>
        </div>
        <div className="adv-checks">
          <Check
            checked={value.autoSubtitleFix}
            onChange={(v) => onChange({ autoSubtitleFix: v })}
            label="自动修正字幕"
            hint="--auto-subtitle-fix"
          />
          <Check
            checked={value.subOnly}
            onChange={(v) => onChange({ subOnly: v })}
            label="仅下载字幕"
            hint="--sub-only，忽略已选视频/音频轨道"
          />
        </div>
      </section>

      <section className="adv-group">
        <div className="adv-group-title">解密</div>
        <div className="adv-grid">
          <label className="adv-field full">
            <span>解密密钥</span>
            <textarea
              rows={2}
              placeholder={'每行一个：KEY 或 KID:KEY，例如\n0123456789abcdef0123456789abcdef'}
              value={value.keys.join('\n')}
              onChange={(e) => onChange({ keys: e.target.value.split('\n') })}
            />
            <div className="hint">--key，可多行填写；十六进制或 Base64</div>
          </label>
          <label className="adv-field">
            <span>密钥文件</span>
            <input
              placeholder="可选：密钥映射文件路径"
              value={value.keyTextFile}
              onChange={(e) => onChange({ keyTextFile: e.target.value })}
            />
            <div className="hint">--key-text-file</div>
          </label>
          <label className="adv-field">
            <span>解密引擎</span>
            <select
              value={value.decryptionEngine}
              onChange={(e) => onChange({ decryptionEngine: e.target.value })}
            >
              <option value="">内核默认</option>
              <option value="MP4DECRYPT">MP4DECRYPT</option>
              <option value="FFMPEG">FFMPEG</option>
              <option value="SHAKA_PACKAGER">SHAKA_PACKAGER</option>
            </select>
            <div className="hint">--decryption-engine</div>
          </label>
          <label className="adv-field full">
            <span>解密程序路径</span>
            <input
              placeholder="可选：mp4decrypt / shaka-packager 可执行文件路径"
              value={value.decryptionBinaryPath}
              onChange={(e) => onChange({ decryptionBinaryPath: e.target.value })}
            />
            <div className="hint">--decryption-binary-path</div>
          </label>
        </div>
        <div className="adv-checks">
          <Check
            checked={value.mp4RealTimeDecryption}
            onChange={(v) => onChange({ mp4RealTimeDecryption: v })}
            label="实时解密 MP4 分片"
            hint="--mp4-real-time-decryption"
          />
        </div>
      </section>

      <section className="adv-group">
        <div className="adv-group-title">直播录制</div>
        <div className="adv-grid">
          <label className="adv-field">
            <span>录制时长限制</span>
            <input
              placeholder="HH:MM:SS，留空不限，如 00:30:00"
              value={value.liveRecordLimit}
              onChange={(e) => onChange({ liveRecordLimit: e.target.value })}
            />
            <div className="hint">--live-record-limit，到时后自动停止录制</div>
          </label>
          <label className="adv-field">
            <span>刷新间隔（秒）</span>
            <NumInput
              value={value.liveWaitTime}
              min={0}
              max={3600}
              onChange={(v) => onChange({ liveWaitTime: v })}
            />
            <div className="hint">--live-wait-time，0 表示由内核自动决定</div>
          </label>
          <label className="adv-field">
            <span>首次分片数量</span>
            <NumInput
              value={value.liveTakeCount}
              min={1}
              max={999}
              onChange={(v) => onChange({ liveTakeCount: v })}
            />
            <div className="hint">--live-take-count（默认 16）</div>
          </label>
        </div>
        <div className="adv-checks">
          <Check
            checked={value.livePerformAsVod}
            onChange={(v) => onChange({ livePerformAsVod: v })}
            label="以点播方式录制"
            hint="--live-perform-as-vod，按点播逻辑处理直播清单"
          />
          <Check
            checked={value.liveRealTimeMerge}
            onChange={(v) => onChange({ liveRealTimeMerge: v })}
            label="实时合并"
            hint="--live-real-time-merge，录制过程中持续合并"
          />
          <Check
            checked={value.liveKeepSegments}
            onChange={(v) => onChange({ liveKeepSegments: v })}
            label="保留分片"
            hint="--live-keep-segments，实时合并时仍保留分片"
          />
          <Check
            checked={value.livePipeMux}
            onChange={(v) => onChange({ livePipeMux: v })}
            label="管道实时混流"
            hint="--live-pipe-mux，通过管道 + ffmpeg 实时输出 TS"
          />
          <Check
            checked={value.liveFixVttByAudio}
            onChange={(v) => onChange({ liveFixVttByAudio: v })}
            label="按音频修正字幕时间"
            hint="--live-fix-vtt-by-audio"
          />
        </div>
        <div className="hint" style={{ marginTop: 10 }}>
          直播录制结束要直接得到成片，建议开启「实时合并」或「管道实时混流」；两者都不开时可能只保留分片文件。
        </div>
      </section>

      <section className="adv-group">
        <div className="adv-group-title">混流扩展与外部媒体</div>
        <div className="adv-grid">
          <label className="adv-field">
            <span>混流器</span>
            <select
              value={value.muxer}
              onChange={(e) => onChange({ muxer: e.target.value })}
            >
              <option value="">内核默认</option>
              <option value="ffmpeg">ffmpeg</option>
              <option value="mkvmerge">mkvmerge</option>
            </select>
            <div className="hint">-M muxer=</div>
          </label>
          <label className="adv-field">
            <span>混流器路径</span>
            <input
              placeholder="可选：mkvmerge 可执行文件路径（不含冒号）"
              value={value.muxerBinPath}
              onChange={(e) => onChange({ muxerBinPath: e.target.value })}
            />
            <div className="hint">-M bin_path=</div>
          </label>
        </div>
        <div className="adv-checks">
          <Check
            checked={value.muxSkipSub}
            onChange={(v) => onChange({ muxSkipSub: v })}
            label="混流时忽略字幕"
            hint="-M skip_sub=true"
          />
          <Check
            checked={value.muxKeep}
            onChange={(v) => onChange({ muxKeep: v })}
            label="混流后保留原始文件"
            hint="-M keep=true"
          />
        </div>
        <div className="mux-imports">
          <div className="mux-imports-head">
            <span>引入外部媒体</span>
            <button
              className="link small"
              onClick={() =>
                onChange({
                  muxImports: [...value.muxImports, { path: '', lang: '', name: '' }],
                })
              }
            >
              + 添加外部媒体
            </button>
          </div>
          {value.muxImports.length === 0 && (
            <div className="hint">
              对应 --mux-import，用于混流外部音轨 / 字幕文件（需绝对路径且文件存在；混流格式不能为「不混流」）
            </div>
          )}
          {value.muxImports.map((imp, idx) => (
            <div className="mux-import-row" key={idx}>
              <input
                className="mux-path"
                placeholder="媒体文件绝对路径"
                value={imp.path}
                onChange={(e) => {
                  const next = value.muxImports.map((x, j) =>
                    j === idx ? { ...x, path: e.target.value } : x,
                  )
                  onChange({ muxImports: next })
                }}
              />
              <input
                className="mux-lang"
                placeholder="语言（如 chi）"
                value={imp.lang}
                onChange={(e) => {
                  const next = value.muxImports.map((x, j) =>
                    j === idx ? { ...x, lang: e.target.value } : x,
                  )
                  onChange({ muxImports: next })
                }}
              />
              <input
                className="mux-name"
                placeholder="名称（可选）"
                value={imp.name}
                onChange={(e) => {
                  const next = value.muxImports.map((x, j) =>
                    j === idx ? { ...x, name: e.target.value } : x,
                  )
                  onChange({ muxImports: next })
                }}
              />
              <button
                className="btn ghost small danger"
                onClick={() => onChange({ muxImports: value.muxImports.filter((_, j) => j !== idx) })}
              >
                移除
              </button>
            </div>
          ))}
        </div>
      </section>

      <section className="adv-group">
        <div className="adv-group-title">选流与过滤</div>
        <div className="adv-grid">
          <label className="adv-field">
            <span>视频选流表达式</span>
            <input
              placeholder="留空用上方勾选；例如 best 或 res=&quot;3840*&quot;:for=best"
              value={value.selectVideo}
              onChange={(e) => onChange({ selectVideo: e.target.value })}
            />
            <div className="hint">--select-video，填写后覆盖视频勾选结果</div>
          </label>
          <label className="adv-field">
            <span>音频选流表达式</span>
            <input
              placeholder="例如 lang=zh:for=all"
              value={value.selectAudio}
              onChange={(e) => onChange({ selectAudio: e.target.value })}
            />
            <div className="hint">--select-audio，填写后覆盖音频勾选结果</div>
          </label>
          <label className="adv-field">
            <span>字幕选流表达式</span>
            <input
              placeholder="例如 lang=zh:for=all"
              value={value.selectSubtitle}
              onChange={(e) => onChange({ selectSubtitle: e.target.value })}
            />
            <div className="hint">--select-subtitle，填写后覆盖字幕勾选结果</div>
          </label>
          <label className="adv-field">
            <span>广告分片关键字</span>
            <input
              placeholder="正则表达式，例如 ad|promo"
              value={value.adKeyword}
              onChange={(e) => onChange({ adKeyword: e.target.value })}
            />
            <div className="hint">--ad-keyword，按分片 URL 关键字过滤广告</div>
          </label>
        </div>
      </section>
    </div>
  )
}
