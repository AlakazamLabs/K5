import { create } from 'zustand'
import { holdSignIn } from '@/lib/hold-sign-in'
import { useConnectHostStore } from './connect-host'

interface ConfirmDialogOptions {
  title: string
  message: string
  confirmLabel?: string
  destructive?: boolean
  /** The no-op button's words (default "Cancel"), e.g. "Keep it". */
  cancelLabel?: string
  /** The no-op is the default: it has focus, so Enter keeps things as they
   *  are (for an action that can't be undone). */
  safeDefault?: boolean
  /** See `DialogCancelOptions.asked`. */
  asked?: boolean | 'slow'
  /** It can't wait for the sign-in screen to go: drawn on top of it. It is
   *  about this computer's app, so it stays when a sign-in ends, too. */
  overSignIn?: boolean
  /** See `ChooseDialogOptions.still`. */
  still?: () => boolean
}

/** One answer of a `choose` dialog (besides Cancel). */
export interface ConfirmChoice {
  id: string
  label: string
  /** The answer Enter gives, drawn as the dialog's main button. */
  primary?: boolean
  /** One plain line under the label: what this answer does. Given on any
   *  choice, the answers stack as rows above Cancel. */
  hint?: string
  /** The safe answer: it has the focus when the dialog opens, so Enter
   *  picks it (Enter presses whichever answer has the focus). */
  safeDefault?: boolean
}

interface ChooseDialogOptions {
  title: string
  /** The body line; empty draws none. */
  message: string
  /** Two (or more) real answers, in the order they show, left to right,
   *  after Cancel (rows above Cancel when they have hints). */
  choices: ConfirmChoice[]
  /** The whole title on hover, for a title cut short (a long name). */
  titleTooltip?: string
  /** See `DialogCancelOptions.asked`. */
  asked?: boolean | 'slow'
  /** `holdSignIn()` from before what was waited for ahead of the question.
   *  That sign-in is over by now: nothing is asked, the answer is Cancel. */
  still?: () => boolean
}

interface ConfirmDialogState {
  isOpen: boolean
  title: string
  message: string
  confirmLabel: string
  confirmDestructive: boolean
  cancelLabel: string
  safeDefault: boolean
  asked: boolean | 'slow'
  overSignIn: boolean
  /** A `choose` title cut short: the whole of it on hover ('': none). */
  titleTooltip: string
  onResolve: ((confirmed: boolean) => void) | null
  /** A `choose` dialog's answers (null: a plain confirm). */
  choices: ConfirmChoice[] | null
  onChoose: ((id: string | null) => void) | null

  confirm: (opts: ConfirmDialogOptions) => Promise<boolean>
  /** A dialog with several real answers and a Cancel that is none of them:
   *  resolves the picked choice's id, or null for Cancel (Esc, ×, a press
   *  outside). For a question where Cancel must not mean either answer. */
  choose: (opts: ChooseDialogOptions) => Promise<string | null>
  close: () => void
}

/** The closed dialog. */
export const CONFIRM_DIALOG_CLOSED = {
  isOpen: false,
  title: '',
  message: '',
  confirmLabel: 'Confirm',
  confirmDestructive: false,
  cancelLabel: 'Cancel',
  safeDefault: false,
  asked: false,
  overSignIn: false,
  titleTooltip: '',
  onResolve: null,
  choices: null,
  onChoose: null,
} as const

/** A question belongs to the sign-in it is asked under, and its answer would go
 *  out under the one of that moment. So when that one ends (sign-out, another
 *  login, another server) it is answered with `cancel`. A silent renewal goes
 *  on with the same. Bound to this one question: `settle` lets go of it.
 *  `cancel` comes at most once, and never after an answer. */
function untilSignInEnds<T>(still: () => boolean, resolve: (answer: T) => void, cancel: T, close: (mine: (answer: T) => void) => void): (answer: T) => void {
  const settle = (answer: T): void => {
    off()
    // Whoever hears of the sign-in first: an answer after it is none.
    resolve(still() ? answer : cancel)
  }
  const off = useConnectHostStore.subscribe(() => {
    if (still()) return
    off()
    close(settle)
  })
  return settle
}

export const useConfirmDialogStore = create<ConfirmDialogState>((set, get) => {
  /** Any dialog already open is answered as cancelled. */
  const cancelOpen = (): void => {
    const current = get()
    if (!current.isOpen) return
    current.onResolve?.(false)
    current.onChoose?.(null)
  }
  return {
    ...CONFIRM_DIALOG_CLOSED,

    confirm: (opts) => {
      return new Promise<boolean>((resolve) => {
        const still = opts.still ?? holdSignIn()
        if (!opts.overSignIn && !still()) return resolve(false)
        cancelOpen()
        set({
          isOpen: true,
          title: opts.title,
          message: opts.message,
          confirmLabel: opts.confirmLabel ?? 'Confirm',
          confirmDestructive: opts.destructive ?? false,
          cancelLabel: opts.cancelLabel ?? 'Cancel',
          safeDefault: opts.safeDefault ?? false,
          asked: opts.asked ?? false,
          overSignIn: opts.overSignIn ?? false,
          titleTooltip: '',
          onResolve: opts.overSignIn ? resolve : untilSignInEnds<boolean>(still, resolve, false, (mine) => void (get().onResolve === mine && get().close())),
          choices: null,
          onChoose: null,
        })
      })
    },

    choose: (opts) => {
      return new Promise<string | null>((resolve) => {
        const still = opts.still ?? holdSignIn()
        if (!still()) return resolve(null)
        cancelOpen()
        set({
          ...CONFIRM_DIALOG_CLOSED,
          isOpen: true,
          title: opts.title,
          message: opts.message,
          choices: opts.choices,
          titleTooltip: opts.titleTooltip ?? '',
          asked: opts.asked ?? false,
          onChoose: untilSignInEnds<string | null>(still, resolve, null, (mine) => void (get().onChoose === mine && get().close())),
        })
      })
    },

    close: () => {
      const { onResolve, onChoose } = get()
      onResolve?.(false)
      onChoose?.(null)
      set({ ...CONFIRM_DIALOG_CLOSED })
    },
  }
})
