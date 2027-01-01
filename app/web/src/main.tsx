import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import App from './App'
import { PlayerPage } from './PlayerPage'
import { initTheme } from './theme'
import './styles.css'

// 渲染前先套用主题，避免首帧闪白
initTheme()

const params = new URLSearchParams(window.location.search)
// Tauri 壳的独立播放窗口会带 play=1 & url=…；主窗口没有这个参数
const standalonePlayer = params.get('play') === '1' && params.has('url')

createRoot(document.getElementById('root')!).render(
  <StrictMode>{standalonePlayer ? <PlayerPage /> : <App />}</StrictMode>,
)
