import { useEffect, useRef } from 'react'
import type { ServerEvent } from './types'

/**
 * 事件流。断线后 1.5s 重连；重连成功会回调 onReconnect，
 * 由调用方重新拉一次全量任务列表做对齐（事件不保证补发）。
 */
export function useEvents(
  onEvent: (e: ServerEvent) => void,
  onReconnect?: () => void,
) {
  const onEventRef = useRef(onEvent)
  const onReconnectRef = useRef(onReconnect)
  onEventRef.current = onEvent
  onReconnectRef.current = onReconnect

  useEffect(() => {
    let ws: WebSocket | null = null
    let timer: number | undefined
    let closed = false
    let hadSession = false

    const connect = () => {
      if (closed) return
      const proto = location.protocol === 'https:' ? 'wss' : 'ws'
      ws = new WebSocket(`${proto}://${location.host}/api/events`)

      ws.onopen = () => {
        if (hadSession) onReconnectRef.current?.()
        hadSession = true
      }
      ws.onmessage = (ev) => {
        try {
          onEventRef.current(JSON.parse(ev.data) as ServerEvent)
        } catch {
          /* 忽略非 JSON 帧 */
        }
      }
      ws.onclose = () => {
        if (closed) return
        timer = window.setTimeout(connect, 1500)
      }
      ws.onerror = () => ws?.close()
    }

    connect()
    return () => {
      closed = true
      if (timer) window.clearTimeout(timer)
      ws?.close()
    }
  }, [])
}
