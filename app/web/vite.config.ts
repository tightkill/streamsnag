import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

// 开发模式把 /api 代理到本地守护进程；端口从 runtime.json 里取，或用环境变量指定
const daemon = process.env.NM3U8DL_DAEMON || 'http://127.0.0.1:8080'

export default defineConfig({
  plugins: [react()],
  build: { outDir: 'dist', emptyOutDir: true },
  server: {
    port: 5173,
    proxy: {
      '/api': { target: daemon, changeOrigin: false, ws: true },
    },
  },
})
