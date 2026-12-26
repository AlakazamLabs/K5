// A list on this computer that doesn't go on from what Home sync knows: it
// was missing or unreadable and starts anew. Compared with what is known, all
// that isn't in it would read as "the person deleted this" and go from the
// server too. So sync is told to join first: both lists together, nothing
// deleted, exactly as on a first sync.
//
// Free of app imports: the stores call it while they load.

interface Kv {
  getItem(key: string): string | null
  setItem(key: string, value: string): void
}

/** Call BEFORE the new list is saved under its key. False: it couldn't be
 *  noted, so the new list must not be saved either. */
export function joinAnew(kv: Kv | null, syncKey: string): boolean {
  if (!kv) return false
  try {
    const raw = kv.getItem(syncKey)
    if (raw === null) return true
    let st: unknown
    try {
      st = JSON.parse(raw)
    } catch {
      // Unreadable: the runner starts it anew, which joins as well.
      return true
    }
    if (!st || typeof st !== 'object' || (st as { merged?: unknown }).merged !== true) return true
    kv.setItem(syncKey, JSON.stringify({ ...st, merged: false }))
    return true
  } catch (err) {
    console.warn('[homes-sync] could not note that the list starts anew:', err)
    return false
  }
}

/** Does sync know of added projects (so that no saved list means a lost one,
 *  not that there never was one)? */
export function knowsProjects(kv: Kv | null, syncKey: string): boolean {
  try {
    const known = (JSON.parse(kv?.getItem(syncKey) ?? 'null') as { known?: Record<string, { kind?: unknown; deleted?: unknown }> } | null)?.known
    return !!known && Object.values(known).some((i) => i?.kind === 'project' && i.deleted !== true)
  } catch {
    return false
  }
}
