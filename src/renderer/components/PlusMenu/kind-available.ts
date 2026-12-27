// Can a blank file of a kind be made on a server? Its own small file, so the
// list as before asks the same question without the New file column's hooks.

import { reportedSupports, scopeMayWrite, type ServerScope } from '@/kessel/server-scope'
import { isWebClient } from '@/lib/is-web'
import type { DocKind } from '@/lib/doc-kinds'

/** Can a blank file of `kind` be made on this server? Every kind's first
 *  request is the free name (fs/untitled-name). */
export function kindAvailable(on: { scope: ServerScope }, kind: DocKind): boolean {
  const { scope } = on
  const make = kind.make
  if (!make || !scope.serverSupports('untitled-files')) return false
  if (!scopeMayWrite(scope, 'fs/untitled-name')) return false
  if ('board' in make) return !isWebClient() && reportedSupports(scope.hostKey, 'board-file-v1') && scopeMayWrite(scope, 'board/file/create')
  if ('binaryTemplate' in make) return scopeMayWrite(scope, 'fs/upload-binary')
  return scopeMayWrite(scope, 'fs/create-untitled')
}
