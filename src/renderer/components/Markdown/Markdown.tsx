import { useContext } from 'react'
import ReactMarkdown, { type Options } from 'react-markdown'
import { useTipsShown } from '@/lib/tip'
import { CHECKBOX_CLASS } from '@/components/ui/Checkbox'
import { MarkdownInGardenContext } from './garden-scope'

/**
 * Drop-in wrapper around `react-markdown` that bypasses the default
 * URL transformer's whitelist so app-specific URL schemes
 * (`message:`, `slack:`, `vscode:`, `cursor:`, `obsidian:`,
 * `facetime:`, etc.) survive into the rendered `<a>` href.
 *
 * react-markdown v9+ ships a `defaultUrlTransform` that only allows
 * `http`, `https`, `mailto`, `tel`, `irc`, `xmpp`. Anything else gets
 * stripped — the rendered link has an empty href, so clicking it
 * silently navigates the webview to the current page (= the whole
 * K2 window appears to "reload"). The capture-phase click handler
 * in `lib/external-link-handler.ts` only sees the empty href and has
 * nothing to forward to LaunchServices.
 *
 * The transform here keeps react-markdown's protection against
 * `javascript:` and `data:` (still genuine XSS vectors inside the
 * webview) but otherwise passes URLs through. The
 * `external-link-handler` then routes any non-http(s) scheme to the
 * macOS opener so Mail / Slack / VSCode / etc. open natively.
 *
 * Use this everywhere you'd previously import `react-markdown`
 * directly. Same prop shape — no other call-site changes needed.
 */

function safeUrlTransform(url: string): string {
  // Strip the same dangerous schemes the default transform blocks.
  // Everything else flows through unmodified — the click handler in
  // lib/external-link-handler.ts decides whether to navigate inside
  // the webview (http/https) or hand off to the OS (everything else).
  const lower = url.trim().toLowerCase()
  if (lower.startsWith('javascript:') || lower.startsWith('data:') || lower.startsWith('vbscript:')) {
    return ''
  }
  return url
}

interface HastNode {
  type?: string
  tagName?: string
  properties?: Record<string, unknown>
  children?: HastNode[]
}

/** A rehype step that draws every task box (`- [x]`, GFM) as the shared
 *  checkbox: its class, Terminal's small cut, and `data-k2-task`, which
 *  globals.css reads to fill it like the accent Button and keep it at full
 *  strength while read-only. Otherwise the browser draws its own box in the
 *  system's accent colour. The box stays disabled: nothing here can change
 *  the text it came from. Not in a Garden (MarkdownInGardenContext), which
 *  keeps the box it always had. */
function markTaskBoxes(): (tree: HastNode) => void {
  const walk = (node: HastNode): void => {
    const p = node.properties
    if (node.type === 'element' && node.tagName === 'input' && p && p.type === 'checkbox') {
      const own = Array.isArray(p.className) ? (p.className as unknown[]) : []
      p.className = [...own.filter((c) => c !== CHECKBOX_CLASS), CHECKBOX_CLASS]
      p.dataK2Chamfer = 'chip'
      p.dataK2Task = ''
      p.disabled = true
    }
    for (const child of node.children ?? []) walk(child)
  }
  return walk
}

/** The widest number an ordered list shows, in characters (a minus sign
 *  counts as one): the start, or its last item, `start + n - 1` (going down
 *  when `reversed`). */
export function orderedListDigits(start: number, count: number, reversed = false): number {
  const first = Number.isFinite(start) ? Math.trunc(start) : 1
  const n = Math.max(count, 1)
  const last = reversed ? first - (n - 1) : first + (n - 1)
  return Math.max(String(first).length, String(last).length)
}

/** A rehype step that tells each numbered list how wide its widest number
 *  is (`--md-ol-digits`, read by globals.css), so the list keeps exactly the
 *  room its own markers need: one digit for 1-9, two for 8-11, three for
 *  98-101. A fixed room clipped "10." or left 1-3 far in. Not in a Garden,
 *  which keeps the room it always had. */
function sizeOrderedLists(): (tree: HastNode) => void {
  const walk = (node: HastNode): void => {
    if (node.type === 'element' && node.tagName === 'ol') {
      const p = (node.properties ??= {})
      const start = typeof p.start === 'number' ? p.start : Number(p.start ?? 1)
      const items = (node.children ?? []).filter((c) => c.type === 'element' && c.tagName === 'li').length
      const reversed = p.reversed === true || p.reversed === ''
      const own = typeof p.style === 'string' && p.style.trim() ? `${p.style.trim().replace(/;$/, '')}; ` : ''
      p.style = `${own}--md-ol-digits: ${orderedListDigits(start, items, reversed)}`
    }
    for (const child of node.children ?? []) walk(child)
  }
  return walk
}

/** A rehype step that drops every `title` (a link's or an image's hover
 *  tip), for "Show hover tips" off. */
function dropTitles(): (tree: HastNode) => void {
  const walk = (node: HastNode): void => {
    if (node.properties && 'title' in node.properties) delete node.properties.title
    for (const child of node.children ?? []) walk(child)
  }
  return walk
}

export default function Markdown(props: Options): React.JSX.Element {
  const tipsShown = useTipsShown()
  const inGarden = useContext(MarkdownInGardenContext)
  const rehypePlugins = [...(props.rehypePlugins ?? []), ...(inGarden ? [] : [markTaskBoxes, sizeOrderedLists]), ...(tipsShown ? [] : [dropTitles])]
  return <ReactMarkdown urlTransform={safeUrlTransform} {...props} rehypePlugins={rehypePlugins} />
}
