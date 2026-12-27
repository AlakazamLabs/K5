// "Save a copy": the text goes beside the file under the first free name
// ("README (copy).md", "README (copy 2).md" …), never over a file there. The
// plain editor and the live one save copies the same way.

import type { ServerScope } from '@/kessel/server-scope'
import { copyPath } from './notices'
import { writeChecked } from './write'

/** Names tried before giving up. */
const COPY_NAMES = 20

/** The copy's path, or null when every name is taken. Throws a failed write. */
export async function saveCopyBeside(scope: ServerScope, path: string, text: string): Promise<string | null> {
  for (let n = 1; n <= COPY_NAMES; n++) {
    const copy = copyPath(path, n)
    const r = await writeChecked(scope, copy, text, null)
    if (r.ok) return copy
    if (r.code !== 'file_exists') break
  }
  return null
}

export const nameOf = (path: string): string => path.slice(path.lastIndexOf('/') + 1)

export const EVERY_NAME_TAKEN = 'every copy name is taken'
