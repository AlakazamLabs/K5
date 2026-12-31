import { create } from 'zustand'
import { randomUUID } from '@/lib/random-uuid'

/** As a `duration`: until the person closes it. */
export const STAYS = 0

export type ToastType = 'success' | 'error' | 'info' | 'warning'

export interface ToastAction {
  label: string
  onClick: () => void
}

export interface Toast {
  id: string
  message: string
  type: ToastType
  duration: number
  action?: ToastAction
}

interface ToastState {
  toasts: Toast[]
  /** Gives its id, for `removeToast`. */
  addToast: (message: string, type: ToastType, duration?: number, action?: ToastAction) => string
  removeToast: (id: string) => void
}

export const useToastStore = create<ToastState>((set, get) => ({
  toasts: [],

  addToast: (message: string, type: ToastType, duration = 6000, action?: ToastAction) => {
    const id = randomUUID()
    const toast: Toast = { id, message, type, duration, action }

    set((state) => ({ toasts: [...state.toasts, toast] }))

    // Auto-remove after duration
    if (duration !== STAYS) setTimeout(() => {
      get().removeToast(id)
    }, duration)
    return id
  },

  removeToast: (id: string) => {
    set((state) => ({ toasts: state.toasts.filter((t) => t.id !== id) }))
  }
}))
