/** A socket as the browser's is, opened and refused by the test: one that is closed says so only later, until then it is
 *  closing; and one that was still connecting says `error` first, and 1006. */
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
  /** What a failed check prints. Without it every missed try of a `waitFor` writes out all that hangs on the socket,
   *  down to the page: more than a second each when the output isn't cut short (`truncateThreshold: 0`). */
  [Symbol.for('nodejs.util.inspect.custom')](): string { return `LiveSocket(${this.url}, ${this.readyState})` }
  send(text: string): void { this.sent.push(text) }
  open(): void { this.readyState = 1; this.tell('open') }
  refuse(): void { this.readyState = 3; this.tell('error'); this.tell('close', 1006) }
  close(): void {
    if (this.readyState >= 2) return
    const connecting = this.readyState === 0
    this.readyState = 2
    setTimeout(() => {
      this.readyState = 3
      if (connecting) this.tell('error')
      this.tell('close', connecting ? 1006 : 1000)
    })
  }
}
