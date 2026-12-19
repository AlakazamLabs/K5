// "Agent sounds on this computer" (Your Settings → Notifications): off keeps
// this computer quiet and changes nothing else. Kept here (localStorage),
// never on a server: a person's choices per agent are the server's and follow
// them to their other computers (`notify/prefs`). On by default. No imports,
// so the settings store can read it without the request layer.

export const LS_SOUNDS_HERE = 'k2.soundsHere'

export function readSoundsHere(): boolean {
  if (typeof localStorage === 'undefined') return true
  try {
    return localStorage.getItem(LS_SOUNDS_HERE) !== 'false'
  } catch {
    return true
  }
}

export function writeSoundsHere(on: boolean): void {
  if (typeof localStorage === 'undefined') return
  try {
    localStorage.setItem(LS_SOUNDS_HERE, on ? 'true' : 'false')
  } catch {
    /* quota / private mode */
  }
}

/** Another window on this computer changed it (the `storage` event reaches
 *  every window but the one that wrote). */
export function onSoundsHereChanged(cb: (on: boolean) => void): () => void {
  if (typeof window === 'undefined') return () => undefined
  const onStorage = (e: StorageEvent): void => {
    if (e.key === LS_SOUNDS_HERE || e.key === null) cb(readSoundsHere())
  }
  window.addEventListener('storage', onStorage)
  return () => window.removeEventListener('storage', onStorage)
}
