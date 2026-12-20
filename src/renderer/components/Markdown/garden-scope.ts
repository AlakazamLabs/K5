import { createContext } from 'react'

/** True under a Garden (ZenRoot, the `[data-zen-root]` scope): Gardens draw
 *  their own look, so the Markdown wrapper leaves task boxes as they were. */
export const MarkdownInGardenContext = createContext(false)
