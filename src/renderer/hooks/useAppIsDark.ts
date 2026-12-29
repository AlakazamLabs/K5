import { useEffect, useState } from 'react'

const isDark = (): boolean => document.documentElement.getAttribute('data-scheme') === 'dark'

/** Is the app drawn dark now (its theme's scheme, live)? */
export function useAppIsDark(): boolean {
  const [dark, setDark] = useState(isDark)
  useEffect(() => {
    const read = (): void => setDark(isDark())
    read()
    const watch = new MutationObserver(read)
    watch.observe(document.documentElement, { attributes: true, attributeFilter: ['data-scheme'] })
    return () => watch.disconnect()
  }, [])
  return dark
}
