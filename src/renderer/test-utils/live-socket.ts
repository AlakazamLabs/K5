/** A socket as the browser's is, opened and refused by the test: closing one that is still connecting says `close`,
 *  1006. */
export class LiveSocket extends EventTarget {
  static readonly CONNECTING = 0
  static readonly OPEN = 1
  static readonly CLOSING = 2
  static readonly CLOSED = 3
  static made: LiveSocket[] = []
  readyState = 0
  binaryType = ''
  sent: string[] = []
  onopen: ((ev: Event) => void) | null = null
  onerror: ((ev: Event) => void) | null = null
  onclose: ((ev: Event) => void) | null = null
  constructor(public url: string) { super(); LiveSocket.made.push(this) }
  private tell(type: 'open' | 'error' | 'close', code?: number): void {
    const ev = Object.assign(new Event(type), code ? { code } : {})
    this[`on${type}`]?.(ev)
    this.dispatchEvent(ev)
  }
  send(text: string): void { this.sent.push(text) }
  open(): void { this.readyState = 1; this.tell('open') }
  refuse(): void { this.readyState = 3; this.tell('error'); this.tell('close', 1006) }
  close(): void {
    if (this.readyState === 3) return
    this.readyState = 3
    queueMicrotask(() => this.tell('close', 1006))
  }
}
