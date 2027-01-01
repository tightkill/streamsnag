import { useEffect, useRef, type ReactNode } from 'react'

interface Props {
  title: string
  /** 可选副标题，显示在标题下方，用于说明弹窗用途 */
  subtitle?: string
  onClose: () => void
  children: ReactNode
  footer?: ReactNode
  wide?: boolean
  className?: string
}

/** 当前打开的弹窗栈：只有最上层响应 Escape，避免多层弹窗同时关闭 */
const modalStack: symbol[] = []

export function Modal({ title, subtitle, onClose, children, footer, wide, className }: Props) {
  const closeRef = useRef(onClose)
  closeRef.current = onClose
  useEffect(() => {
    const id = Symbol('modal')
    modalStack.push(id)
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return
      if (modalStack[modalStack.length - 1] !== id) return
      closeRef.current()
    }
    window.addEventListener('keydown', onKey)
    return () => {
      window.removeEventListener('keydown', onKey)
      const index = modalStack.indexOf(id)
      if (index >= 0) modalStack.splice(index, 1)
    }
  }, [])

  return (
    <div className="overlay" onMouseDown={onClose}>
      <div
        className={`modal${wide ? ' modal-wide' : ''}${className ? ` ${className}` : ''}`}
        onMouseDown={(e) => e.stopPropagation()}
        role="dialog"
        aria-label={title}
      >
        <header className="modal-head">
          <div className="modal-head-text">
            <h2>{title}</h2>
            {subtitle && <p className="modal-subtitle">{subtitle}</p>}
          </div>
          <button className="icon" onClick={onClose} aria-label="关闭">
            <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.6">
              <path d="M2.5 2.5l7 7m0-7-7 7" strokeLinecap="round" />
            </svg>
          </button>
        </header>
        <div className="modal-body">{children}</div>
        {footer && <footer className="modal-foot">{footer}</footer>}
      </div>
    </div>
  )
}
