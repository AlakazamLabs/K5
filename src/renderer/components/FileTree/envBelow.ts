// The .env files in the folders right under a room's root, for the Files drawer's Environment section. One listing per
// folder, one after another, so only when somebody can see what comes of it: with the section open, or when the root has
// no .env file itself (then the section is there only if a folder has one).
//
//   - It ends with its room: another agent opened, or the drawer closed. What it found is never another room's.
//   - Searched to the end, with an answer from every folder, it is kept for the session (./treeMemory).

import { useEffect, useMemo, useState } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { daemonCliGet } from '@/lib/daemon-cli'
import { normalizeFsReadDir } from '@/lib/fs-read-dir'
import { keepTree, keptTree } from './treeMemory'
import type { FileEntry } from './treeView'

const NOT_SEARCHED: ReadonlySet<string> = new Set(['node_modules', 'target', 'dist', 'build', '.git', 'vendor'])
const isEnvFile = (e: FileEntry): boolean => !e.isDirectory && (e.name.startsWith('.env') || e.name === 'env' || e.name.endsWith('.env'))
const NONE: FileEntry[] = []

export interface EnvBelowInput {
  scope: ServerScope
  /** The room (treeMemoryKey). */
  memoryKey: string
  /** The root's listing; undefined: not read yet. */
  root: readonly FileEntry[] | undefined
  /** The section is open. */
  open: boolean
  /** A listing the tree has already. */
  listed: (dir: string) => readonly FileEntry[] | undefined
}

/** Every .env file to show: the root's and those found below it. `again`: forget what was found below. */
export function useEnvFiles({ scope, memoryKey, root, open, listed }: EnvBelowInput): { files: FileEntry[]; again: () => void } {
  const [below, setBelow] = useState<{ key: string; files: FileEntry[]; done: boolean }>({ key: '', files: NONE, done: false })
  const mine = below.key === memoryKey ? below : null
  const own = useMemo(() => (root ?? NONE).filter(isEnvFile), [root])
  const wanted = root !== undefined && mine?.done !== true && (open || own.length === 0)
  useEffect(() => {
    if (!wanted || !root) return
    const kept = keptTree(memoryKey)?.envBelow
    if (kept) return setBelow({ key: memoryKey, files: kept, done: true })
    let gone = false
    const dirs = root.filter((e) => e.isDirectory && !e.name.startsWith('.') && !NOT_SEARCHED.has(e.name)).map((e) => e.path)
    void (async () => {
      const found: FileEntry[] = []
      let all = true
      for (const dir of dirs) {
        try {
          const rows = listed(dir) ?? (normalizeFsReadDir(await daemonCliGet(scope, 'fs/read-dir', { path: dir, show_hidden: true })) as FileEntry[])
          if (gone) return
          const here = rows.filter(isEnvFile)
          if (here.length === 0) continue
          found.push(...here)
          setBelow({ key: memoryKey, files: [...found], done: false })
        } catch {
          if (gone) return
          all = false // refused, or no answer: the others are still searched
        }
      }
      if (all) keepTree(memoryKey, { envBelow: found })
      setBelow({ key: memoryKey, files: found, done: true })
    })()
    return () => {
      gone = true
    }
    // The root's listing as it was when the search began: a file written meanwhile doesn't start it anew.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [memoryKey, wanted])
  const files = useMemo(() => {
    const byPath = new Map([...own, ...(mine?.files ?? NONE)].map((e) => [e.path, e]))
    return [...byPath.values()].sort((a, b) => a.path.localeCompare(b.path))
  }, [own, mine])
  const again = (): void => {
    keepTree(memoryKey, { envBelow: undefined })
    setBelow({ key: '', files: NONE, done: false })
  }
  return { files, again }
}
