// What arrives live while a list is being read from the server, and what is done to it meanwhile, kept over the read's
// answer: the answer may have been written before. Each change is noted as it is made, and made again on top of the
// answer. (The answer newer than the last change heard: the next change is on its way.) Changes are made twice then, so
// each must say what is, not what is different.

export type ListChange<T> = (list: T[]) => T[]

export interface LiveReplay<T> {
  /** A live change, made now. */
  note(change: ListChange<T>): void
  /** A read goes out. Returns its end: what happened since, as one change. */
  read(): () => ListChange<T>
}

export function liveReplay<T>(): LiveReplay<T> {
  const reads = new Set<ListChange<T>[]>()
  return {
    note: (change) => {
      for (const since of reads) since.push(change)
    },
    read: () => {
      const since: ListChange<T>[] = []
      reads.add(since)
      return () => {
        reads.delete(since)
        return (list) => since.reduce((l, change) => change(l), list)
      }
    },
  }
}
