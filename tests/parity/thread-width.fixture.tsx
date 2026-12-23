// Served by the harness's vite to thread-width.spec.ts: a pane of a given width with the app's own message rows in it.
import { createRoot } from 'react-dom/client'
import { flushSync } from 'react-dom'
import { HomeChatMessageRow } from '@/components/HomeChat/HomeChatMessageRow'
import { ThreadChatScope } from '@/components/Thread/ThreadChat'
import { createFoldHost, FoldContext } from '@/components/Thread/MessageFold'
import { THREAD_NARROW_PX, threadBubbleMaxWidth, ThreadMessageColumn } from '@/components/Thread/ThreadColumn'
import { ThreadBubble } from '@/components/Thread/ThreadZenKit'
import type { OverlayThreadItem } from '@/components/SessionView/overlayThread'

export interface Case {
  id: string
  mine: boolean
  body: string
  author?: string
  /** A file of this name on the message. */
  file?: string
  /** Drawn as a Home chat's row, answering a message with this line. */
  homeReply?: string
}

const T0 = 1_762_700_000
const nothing = { react: () => {}, reply: () => {}, jump: () => {}, who: async () => [] }

function Row({ c }: { c: Case }): React.JSX.Element {
  const author = c.author ?? 'sales'
  if (c.homeReply !== undefined) {
    const m = { id: c.id, seq: 1, author, body: c.body, createdAt: T0, replyTo: 'm0', reactions: [], deleted: false }
    return (
      <HomeChatMessageRow
        m={m as never}
        mine={c.mine}
        author={author}
        timeLabel="2m"
        still
        runStart
        tail
        reply={{ state: 'loaded', author: 'Ana', line: c.homeReply } as never}
        flash={false}
        readOnly={false}
        actions={nothing}
      />
    )
  }
  const attachments = c.file ? [{ kind: 'file', state: 'ok', path: `files/${c.file}`, name: c.file, mime: 'application/zip', size: 2048 }] : undefined
  const item = { collection: 'thread', seq: 1, id: c.id, doc: { id: c.id, kind: 'text', from: author, created_at: T0, body: c.body, attachments } }
  return (
    <ThreadBubble item={item as unknown as OverlayThreadItem} mine={c.mine} author={c.mine ? 'You' : author} timeLabel="2m" viewer={null} still runStart tail receipt={c.mine ? 'delivered' : null} />
  )
}

/** Draws `cases` in a pane `width` px wide over the app, in place of the last one. */
export function show(width: number, cases: Case[]): void {
  document.getElementById('width-pane')?.remove()
  const pane = document.createElement('div')
  pane.id = 'width-pane'
  pane.style.cssText = `position:fixed;left:200px;top:0;width:${width}px;height:100%;z-index:99999;background:var(--color-bg);display:flex`
  document.body.append(pane)
  // The Thread's own rule for a message's share, as a box to measure.
  const share = <div data-share="" style={{ height: 0, width: threadBubbleMaxWidth(width - 24 < THREAD_NARROW_PX) }} />
  // The open Thread folds a long message ("See more"); so does this.
  const folds = createFoldHost({})
  flushSync(() =>
    createRoot(pane).render(
      <ThreadChatScope className="flex min-w-0 flex-1 flex-col" style={{ minWidth: 0 }}>
        <div data-list="" className="min-h-0 flex-1 overflow-y-auto" style={{ padding: 12, background: 'var(--zen-canvas)' }}>
          <FoldContext.Provider value={folds}>
            <ThreadMessageColumn gap={14}>
              {cases.map((c) => (
                <Row key={c.id} c={c} />
              ))}
              {share}
            </ThreadMessageColumn>
          </FoldContext.Provider>
        </div>
      </ThreadChatScope>,
    ),
  )
}
