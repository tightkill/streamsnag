import { useCallback, useEffect, useState } from 'react'

export type ThemeMode = 'system' | 'light' | 'dark'
export type ResolvedTheme = 'light' | 'dark'

const STORAGE_KEY = 'streamsnag.theme'
const EVENT = 'streamsnag:theme'

export function getThemeMode(): ThemeMode {
  try {
    const value = window.localStorage.getItem(STORAGE_KEY)
    if (value === 'light' || value === 'dark' || value === 'system') return value
  } catch {
    /* 隐私模式或存储被禁用时退回跟随系统 */
  }
  return 'system'
}

function systemTheme(): ResolvedTheme {
  return window.matchMedia?.('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'
}

export function resolveTheme(mode: ThemeMode): ResolvedTheme {
  return mode === 'system' ? systemTheme() : mode
}

export function applyTheme(mode: ThemeMode) {
  const resolved = resolveTheme(mode)
  const root = document.documentElement
  root.dataset.theme = resolved
  root.dataset.themeMode = mode
  root.style.colorScheme = resolved
}

export function setThemeMode(mode: ThemeMode) {
  try {
    if (mode === 'system') window.localStorage.removeItem(STORAGE_KEY)
    else window.localStorage.setItem(STORAGE_KEY, mode)
  } catch {
    /* 存不下也只影响下次启动 */
  }
  applyTheme(mode)
  window.dispatchEvent(new CustomEvent<ThemeMode>(EVENT, { detail: mode }))
}

/** 应用启动时调用一次：套用已保存主题，并在「跟随系统」时监听系统切换。 */
export function initTheme() {
  applyTheme(getThemeMode())
  const media = window.matchMedia?.('(prefers-color-scheme: dark)')
  if (!media) return
  const onChange = () => {
    if (getThemeMode() === 'system') applyTheme('system')
  }
  if (typeof media.addEventListener === 'function') media.addEventListener('change', onChange)
  else media.addListener(onChange)
}

/** 组件里读写主题：当前模式、解析后的主题，以及切换函数。 */
export function useTheme() {
  const [mode, setMode] = useState<ThemeMode>(() => getThemeMode())
  const [resolved, setResolved] = useState<ResolvedTheme>(() => resolveTheme(getThemeMode()))

  useEffect(() => {
    const sync = () => {
      const next = getThemeMode()
      setMode(next)
      setResolved(resolveTheme(next))
    }
    const onChange = (e: Event) => {
      const detail = (e as CustomEvent<ThemeMode>).detail
      if (detail === 'light' || detail === 'dark' || detail === 'system') {
        setMode(detail)
        setResolved(resolveTheme(detail))
      }
    }
    const media = window.matchMedia?.('(prefers-color-scheme: dark)')
    window.addEventListener(EVENT, onChange)
    window.addEventListener('storage', sync)
    media?.addEventListener?.('change', sync)
    return () => {
      window.removeEventListener(EVENT, onChange)
      window.removeEventListener('storage', sync)
      media?.removeEventListener?.('change', sync)
    }
  }, [])

  const change = useCallback((next: ThemeMode) => {
    setThemeMode(next)
    setMode(next)
    setResolved(resolveTheme(next))
  }, [])

  return { mode, resolved, setMode: change }
}
