/**
 * UI 布局自查：启动 mock daemon + headless Chrome（CDP），对每个视图截图。
 * 用法：node ui-screens.mjs   （截图输出到 docs/screenshots/ui2-*.png）
 */
import { spawn } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const here = path.dirname(fileURLToPath(import.meta.url))
const outDir = path.resolve(here, '../../../docs/screenshots')
const CHROME = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
const DEBUG_PORT = 9223
const PORTS = { tasks: 5191, empty: 5192, onboarding: 5193 }

// ---------- 启动 mock ----------
const mock = spawn('node', [
  path.join(here, 'mock-daemon.mjs'),
  '--port', String(PORTS.tasks), '--mode', 'tasks',
  '--port', String(PORTS.empty), '--mode', 'empty',
  '--port', String(PORTS.onboarding), '--mode', 'onboarding',
], { stdio: ['ignore', 'pipe', 'inherit'] })
await new Promise((ok, err) => {
  mock.stdout.on('data', (d) => String(d).includes('ready') ? ok() : null)
  mock.on('error', err)
  setTimeout(ok, 2000)
})

// ---------- 启动 Chrome ----------
const profile = fs.mkdtempSync('/tmp/nm3-chrome-')
const chrome = spawn(CHROME, [
  '--headless=new',
  '--no-sandbox',
  '--disable-gpu',
  '--hide-scrollbars',
  '--no-first-run',
  `--remote-debugging-port=${DEBUG_PORT}`,
  `--user-data-dir=${profile}`,
  '--window-size=1280,900',
  'about:blank',
], { stdio: 'ignore' })

await new Promise((ok) => setTimeout(ok, 1200))

// ---------- CDP 最小封装 ----------
let msgId = 0
const pending = new Map()
let ws

async function connectCdp() {
  for (let i = 0; i < 20; i++) {
    try {
      const list = await (await fetch(`http://127.0.0.1:${DEBUG_PORT}/json/list`)).json()
      const page = list.find((t) => t.type === 'page')
      if (page) {
        ws = new WebSocket(page.webSocketDebuggerUrl)
        await new Promise((ok, err) => { ws.onopen = ok; ws.onerror = err })
        ws.onmessage = (ev) => {
          const m = JSON.parse(ev.data)
          if (m.id && pending.has(m.id)) {
            pending.get(m.id)(m)
            pending.delete(m.id)
          }
        }
        return
      }
    } catch { /* chrome 未就绪 */ }
    await new Promise((ok) => setTimeout(ok, 300))
  }
  throw new Error('无法连接 Chrome CDP')
}

function send(method, params = {}, sessionId) {
  const id = ++msgId
  return new Promise((ok, err) => {
    pending.set(id, (m) => (m.error ? err(new Error(m.error.message)) : ok(m.result)))
    ws.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }))
  })
}

async function evaljs(expr, awaitPromise = true) {
  const r = await send('Runtime.evaluate', {
    expression: expr,
    awaitPromise,
    returnByValue: true,
  })
  return r.result?.value
}

const sleep = (ms) => new Promise((ok) => setTimeout(ok, ms))

async function navigate(url, waitMs = 900) {
  await send('Page.enable')
  await send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 900, deviceScaleFactor: 2, mobile: false })
  await send('Page.navigate', { url })
  await sleep(waitMs)
}

async function shot(name) {
  const r = await send('Page.captureScreenshot', { format: 'png' })
  fs.mkdirSync(outDir, { recursive: true })
  const file = path.join(outDir, name)
  fs.writeFileSync(file, Buffer.from(r.data, 'base64'))
  console.log('已截图', file)
}

const reactSet = (el, value) => {
  const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value').set
  setter.call(el, value)
  el.dispatchEvent(new Event('input', { bubbles: true }))
}

const clickByText = (selector, text) => {
  const el = [...document.querySelectorAll(selector)].find(
    (n) => n.textContent.trim().includes(text),
  )
  if (!el) return 'NOT_FOUND'
  el.click()
  return 'OK'
}

await connectCdp()

// 1. 任务列表（多种状态卡片）
await navigate(`http://127.0.0.1:${PORTS.tasks}/`)
await shot('ui2-tasks.png')

// 2. 空状态
await navigate(`http://127.0.0.1:${PORTS.empty}/`)
await shot('ui2-empty.png')

// 3. 设置页（下载分区）
await navigate(`http://127.0.0.1:${PORTS.tasks}/`)
await evaljs(`(${clickByText})('.settings-nav button, .nav-item', '设置') || (${clickByText})('.nav-item', '设置')`)
await sleep(700)
await shot('ui2-settings-service.png')
await evaljs(`(${clickByText})('.settings-nav button', '下载')`)
await sleep(400)
await shot('ui2-settings-download.png')
await evaljs(`(${clickByText})('.settings-nav button', '网络与代理')`)
await sleep(400)
await shot('ui2-settings-network.png')

// 4. 新建任务弹窗（解析 → 选流 → 输出设置）
await navigate(`http://127.0.0.1:${PORTS.tasks}/`)
await evaljs(`(${clickByText})('.nav-new', '新建任务')`)
await sleep(400)
await evaljs(`(() => { const i = document.querySelector('.modal input.grow'); (${reactSet})(i, 'https://demo.example.com/video/master.m3u8'); return 'OK' })()`)
await evaljs(`(${clickByText})('.modal button.btn', '解析')`)
await sleep(800)
await shot('ui2-newtask-streams.png')
// 目录选择弹层
await evaljs(`(${clickByText})('.modal button.btn', '选择')`)
await sleep(600)
await shot('ui2-dirpicker.png')
await evaljs(`(${clickByText})('.overlay button', '取消')`)
await sleep(300)

// 5. 首次使用引导
await navigate(`http://127.0.0.1:${PORTS.onboarding}/`, 1200)
await shot('ui2-onboarding.png')

chrome.kill()
mock.kill()
process.exit(0)
