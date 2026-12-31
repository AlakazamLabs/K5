// The texts kept on this computer, for tests of who uses them: by the server's
// key and the path alone, whoever they are kept for (lib/editor/save-model/drafts.ts).

import { dropWaiting, clearDraft as clear, dropLeftover, OWN_DRAFTS, putDraft as put, putWaiting, type Draft, type DraftHome, type DraftMore } from '@/lib/editor/save-model/drafts'

const home = (hostKey: string, id = ''): DraftHome => ({ ...OWN_DRAFTS, hostKey, id, own: hostKey === 'local' })

/** One from before. `pinned`: it waits for a choice, by its id. */
export const putDraft = (hostKey: string, path: string, text: string, base: string | null, more: DraftMore = {}): Promise<boolean> =>
  more.pinned ? putWaiting(home(hostKey), path, text, base, more.id ?? '', { mark: more.mark, date: more.date }) : put(home(hostKey, more.id), path, text, base, undefined, { mark: more.mark, date: more.date })

/** An open file's own, or one that waits. */
export const clearDraft = async (hostKey: string, path: string, id: string): Promise<void> => {
  await clear(home(hostKey, id), path)
  await dropWaiting(home(hostKey), path, id)
}
export const dropDraft = dropLeftover

/** What the database has, those that wait first, then the newest first. */
export async function draftsOf(hostKey: string, path: string): Promise<Draft[]> {
  const rows = await new Promise<Draft[]>((resolve, reject) => {
    const open = indexedDB.open('k2.editor-drafts', 1)
    open.onupgradeneeded = () => void open.result.createObjectStore('drafts', { keyPath: 'key' })
    open.onerror = () => reject(open.error)
    open.onsuccess = () => {
      const all = open.result.transaction('drafts').objectStore('drafts').getAll()
      all.onerror = () => reject(all.error)
      all.onsuccess = () => {
        open.result.close()
        resolve(all.result as Draft[])
      }
    }
  })
  return rows.filter((d) => d.hostKey === hostKey && d.path === path).sort((a, b) => Number(!!b.pinned) - Number(!!a.pinned) || b.savedAt - a.savedAt).map((d) => ({ ...d, id: d.waits ?? d.id }))
}

/** The newest one that doesn't wait for a choice. */
export const getDraft = async (hostKey: string, path: string): Promise<Draft | null> => (await draftsOf(hostKey, path)).find((d) => !d.pinned) ?? null
