/** What `work` gives, or null when it takes longer than `ms`. */
export function within<T>(work: Promise<T>, ms: number): Promise<T | null> {
  return new Promise((resolve, reject) => {
    const t = setTimeout(() => resolve(null), ms)
    work.then(resolve, reject).finally(() => clearTimeout(t))
  })
}
