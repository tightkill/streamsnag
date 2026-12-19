export interface CurlImport {
  url: string
  headers: string[]
}

/** 按 shell 规则切分 cURL 命令（支持单/双引号、转义、$'...' 与反斜杠换行）。 */
function tokenize(input: string): string[] {
  const s = input.replace(/\r\n/g, '\n').replace(/\\[ \t]*\n/g, ' ')
  const tokens: string[] = []
  let cur = ''
  let has = false
  let i = 0
  while (i < s.length) {
    const ch = s[i]
    if (/\s/.test(ch)) {
      if (has) {
        tokens.push(cur)
        cur = ''
        has = false
      }
      i++
      continue
    }
    if (ch === "'") {
      has = true
      i++
      const end = s.indexOf("'", i)
      if (end === -1) {
        cur += s.slice(i)
        i = s.length
      } else {
        cur += s.slice(i, end)
        i = end + 1
      }
      continue
    }
    if (ch === '$' && s[i + 1] === "'") {
      has = true
      i += 2
      while (i < s.length && s[i] !== "'") {
        if (s[i] === '\\' && i + 1 < s.length) {
          const n = s[i + 1]
          if (n === 'x' && /^[0-9a-fA-F]{2}$/.test(s.slice(i + 2, i + 4))) {
            cur += String.fromCharCode(parseInt(s.slice(i + 2, i + 4), 16))
            i += 4
            continue
          }
          const map: Record<string, string> = {
            n: '\n',
            r: '\r',
            t: '\t',
            '\\': '\\',
            "'": "'",
            '"': '"',
          }
          cur += map[n] ?? n
          i += 2
          continue
        }
        cur += s[i++]
      }
      if (s[i] === "'") i++
      continue
    }
    if (ch === '"') {
      has = true
      i++
      while (i < s.length && s[i] !== '"') {
        if (s[i] === '\\' && i + 1 < s.length && '"\\$`\n'.includes(s[i + 1])) {
          if (s[i + 1] !== '\n') cur += s[i + 1]
          i += 2
          continue
        }
        cur += s[i++]
      }
      if (s[i] === '"') i++
      continue
    }
    if (ch === '\\' && i + 1 < s.length) {
      has = true
      cur += s[i + 1]
      i += 2
      continue
    }
    has = true
    cur += ch
    i++
  }
  if (has) tokens.push(cur)
  return tokens
}

const SKIP_HEADER = new Set([
  'host',
  'content-length',
  'connection',
  'accept-encoding',
  'keep-alive',
  'proxy-connection',
  'te',
  'upgrade',
])

const VALUE_FLAGS = new Set([
  '-X',
  '--request',
  '-d',
  '--data',
  '--data-raw',
  '--data-binary',
  '--data-urlencode',
  '--json',
  '-F',
  '--form',
  '-o',
  '--output',
  '-u',
  '--user',
  '--connect-timeout',
  '-m',
  '--max-time',
  '--retry',
  '-x',
  '--proxy',
  '--cacert',
  '--cert',
  '--key',
  '--resolve',
  '--interface',
  '--limit-rate',
  '-T',
  '--upload-file',
  '-w',
  '--write-out',
  '-c',
  '--cookie-jar',
])

function isHttpUrl(s: string): boolean {
  return /^https?:\/\/\S+$/i.test(s)
}

function looksLikePlaylist(s: string): boolean {
  return /\.(m3u8|m3u|mpd)([?#]|$)/i.test(s) || /m3u8/i.test(s)
}

/** 把浏览器「Copy as cURL」的文本解析成链接 + 请求头列表。 */
export function parseCurl(input: string): CurlImport | null {
  const trimmed = input.trim()
  if (!/^curl(\s|$)/i.test(trimmed)) return null
  const tokens = tokenize(trimmed)
  if (tokens.length < 2) return null

  const headers: { name: string; value: string }[] = []
  const cookies: string[] = []
  const candidates: string[] = []
  let explicitUrl = ''

  const addHeader = (name: string, value: string) => {
    const n = name.trim()
    const v = value.trim()
    if (!n || !v || n.startsWith(':')) return
    if (SKIP_HEADER.has(n.toLowerCase())) return
    const key = n.toLowerCase()
    const existing = headers.find((h) => h.name.toLowerCase() === key)
    if (existing) {
      if (key === 'cookie') existing.value = `${existing.value}; ${v}`
      else existing.value = v
    } else {
      headers.push({ name: n, value: v })
    }
  }

  for (let i = 1; i < tokens.length; i++) {
    const t = tokens[i]
    const takeValue = () => {
      if (i + 1 < tokens.length) return tokens[++i]
      return ''
    }
    if (t === '-H' || t === '--header') {
      const raw = takeValue()
      const idx = raw.indexOf(':')
      if (idx > 0) addHeader(raw.slice(0, idx), raw.slice(idx + 1))
      continue
    }
    if (t.startsWith('--header=')) {
      const raw = t.slice('--header='.length)
      const idx = raw.indexOf(':')
      if (idx > 0) addHeader(raw.slice(0, idx), raw.slice(idx + 1))
      continue
    }
    if (t === '-b' || t === '--cookie') {
      const v = takeValue()
      if (v.includes('=')) cookies.push(v)
      continue
    }
    if (t.startsWith('--cookie=')) {
      const v = t.slice('--cookie='.length)
      if (v.includes('=')) cookies.push(v)
      continue
    }
    if (t === '-A' || t === '--user-agent') {
      addHeader('User-Agent', takeValue())
      continue
    }
    if (t === '-e' || t === '--referer') {
      addHeader('Referer', takeValue())
      continue
    }
    if (t === '--url') {
      const v = takeValue()
      if (isHttpUrl(v)) explicitUrl = v
      continue
    }
    if (t.startsWith('--url=')) {
      const v = t.slice('--url='.length)
      if (isHttpUrl(v)) explicitUrl = v
      continue
    }
    if (VALUE_FLAGS.has(t)) {
      takeValue()
      continue
    }
    if (t.startsWith('-')) continue
    if (isHttpUrl(t)) candidates.push(t)
  }

  if (cookies.length) addHeader('Cookie', cookies.join('; '))
  const url = explicitUrl || candidates.find(looksLikePlaylist) || candidates[0] || ''
  if (!url) return null

  // 常用鉴权头排前面，方便用户在文本框里确认
  const priority: Record<string, number> = {
    cookie: 0,
    referer: 1,
    origin: 2,
    'user-agent': 3,
    authorization: 4,
  }
  headers.sort(
    (a, b) =>
      (priority[a.name.toLowerCase()] ?? 99) - (priority[b.name.toLowerCase()] ?? 99),
  )
  return {
    url,
    headers: headers.map((h) => `${h.name}: ${h.value}`),
  }
}
